use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, AgentModel, FactoryBody, FactoryRecord,
    FactorySettings, IdentityKey, Plan, Provider,
};
use foundry_proto::messages::{AGENT_PROVIDERS_SINCE, RELAY_TURNS_SINCE};

use foundry_holder::protocol::Request;
use foundry_proto::ids::{AccountId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::settings::{CODEX_KEYS, EditValue, ProviderAccounts};
use foundry_proto::state::SessionState;

use super::*;
use crate::secrets::{GATEWAY, MemorySecrets, Secrets as _};
use crate::sessions::{Config, Sessions};
use crate::terminals::Terminals;

const BELOW: u16 = AGENT_PROVIDERS_SINCE - 1;
const OLDER: &str = "m1 runs an older Foundry, which cannot run Codex. Update it, or \
                             remove it from the fleet, then try again.";
const NOT_KNOWN: &str = "Foundry cannot tell yet whether m1 can run Codex. Bring it \
                                 online, or remove it from the fleet, then try again.";
const ADD_AGAIN: &str = "studio-mac runs an older Foundry. Update it, then add it again.";

fn chatgpt() -> IdentityKey {
    IdentityKey::new("chatgpt", "tom")
}

fn key() -> IdentityKey {
    IdentityKey::new("key", "ak-1")
}

fn claude() -> IdentityKey {
    IdentityKey::new("acme", "dev1@acme.dev")
}

fn codex_accounts() -> [(Provider, IdentityKey); 3] {
    [
        (Provider::Codex, chatgpt()),
        (Provider::Codex, key()),
        (Provider::Claude, key()),
    ]
}

fn disable(provider: Provider, identity: IdentityKey, disabled: bool) -> Edit {
    Edit::DisableAccount {
        provider,
        identity,
        disabled,
    }
}

fn remove(provider: Provider, identity: IdentityKey, removed: bool) -> Edit {
    Edit::RemoveAccount {
        provider,
        identity,
        removed,
        re_add: None,
    }
}

fn disabled(provider: Provider, disabled: &[IdentityKey]) -> Edit {
    Edit::SetDisabledAccounts {
        provider,
        disabled: disabled.iter().cloned().collect(),
    }
}

fn removed(provider: Provider, removed: &[IdentityKey]) -> Edit {
    Edit::SetRemovedAccounts {
        provider,
        removed: removed.iter().cloned().collect(),
    }
}

fn adding() -> Vec<Edit> {
    let mut edits = vec![
        Edit::AppendAccount {
            provider: Provider::Codex,
            identity: IdentityKey::new("chatgpt", "ana"),
        },
        Edit::SetAccountOrder {
            provider: Provider::Codex,
            order: Vec::new(),
        },
    ];
    for (provider, identity) in codex_accounts() {
        edits.push(disable(provider, identity.clone(), false));
        edits.push(remove(provider, identity, false));
        edits.push(disabled(provider, &[]));
        edits.push(removed(provider, &[]));
    }
    edits
}

fn taking_away() -> Vec<Edit> {
    let mut edits = vec![Edit::SetFactory {
        settings: FactorySettings::default(),
    }];
    for (provider, identity) in codex_accounts() {
        edits.push(disable(provider, identity.clone(), true));
        edits.push(remove(provider, identity, true));
        edits.push(disabled(provider, &[chatgpt(), key(), claude()]));
        edits.push(removed(provider, &[chatgpt(), key(), claude()]));
    }
    edits
}

fn claudes() -> Vec<Edit> {
    vec![
        Edit::AppendAccount {
            provider: Provider::Claude,
            identity: claude(),
        },
        Edit::SetAccountOrder {
            provider: Provider::Claude,
            order: vec![claude()],
        },
        disable(Provider::Claude, claude(), false),
        remove(Provider::Claude, claude(), false),
        disabled(Provider::Claude, &[key()]),
        removed(Provider::Claude, &[key()]),
    ]
}

fn fleet() -> SharedSettings {
    let mut settings = base();
    settings.factory = Some(FactorySettings {
        codex: Some(AgentModel {
            model: "gpt-5.5".into(),
            effort: "high".into(),
        }),
        ..FactorySettings::default()
    });
    for provider in [Provider::Codex, Provider::Claude] {
        let held = settings.accounts.providers.entry(provider).or_default();
        held.disabled = [key(), claude()].into();
        held.removed = [key(), claude()].into();
    }
    let codex = settings
        .accounts
        .providers
        .get_mut(&Provider::Codex)
        .unwrap();
    codex.order = vec![chatgpt()];
    codex.disabled.insert(chatgpt());
    codex.removed.insert(chatgpt());
    settings
}

fn acting_here(
    settings: SharedSettings,
    other: Option<u16>,
) -> (tempfile::TempDir, Arc<Coordinator>) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
    store.apply_settings(settings).unwrap();
    if let Some(protocol) = other {
        store.note_factory_link(id(B), protocol).unwrap();
    }
    let store = Arc::new(Mutex::new(store));
    let peers = Peers::new(id(A), store.clone(), Arc::new(NoDial));
    (dir, Arc::new(Coordinator::new(id(A), store, peers)))
}

struct RunningClaude {
    store: Arc<Mutex<Store>>,
    terminals: Arc<Terminals>,
    _sessions: Sessions,
    data: tempfile::TempDir,
    _worktree: tempfile::TempDir,
    server: tokio::task::JoinHandle<()>,
    id: SessionId,
    terminal: TerminalId,
}

impl RunningClaude {
    async fn start(coordinator: &Coordinator) -> Self {
        let data = tempfile::Builder::new()
            .prefix("fc")
            .tempdir_in(crate::test_temp::test_temp_root())
            .unwrap();
        let script = data.path().join("script.yaml");
        std::fs::write(
            &script,
            "- wait_input\n\
                     - hook: {event: UserPromptSubmit}\n\
                     - wait_input\n\
                     - hook: {event: Stop}\n\
                     - wait_input\n",
        )
        .unwrap();
        let (me, store) = (coordinator.me, coordinator.store.clone());
        let holder = built("foundry-holder");
        let terminals = Arc::new(Terminals::new(me, store.clone(), data.path(), holder));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        secrets.set(GATEWAY, "gw-key-madeUp0123456789").unwrap();
        let config = Config {
            claude: vec![
                built("foundry-fake-agent").to_string_lossy().into_owned(),
                "--script".into(),
                script.to_string_lossy().into_owned(),
            ],
            codex: vec!["codex".into()],
            agy: vec!["agy".into()],
            grok: vec!["grok".into()],
            foundryd: "foundryd".into(),
            claude_json: data.path().join(".claude.json"),
            hook_port: listener.local_addr().unwrap().port(),
            gateway_url: Some("http://127.0.0.1:9/gateway".into()),
            sandbox: None,
        };
        let sessions = Sessions::new(me, store.clone(), terminals.clone(), data.path(), config)
            .with_secrets(secrets);
        let hooks = sessions
            .router()
            .into_make_service_with_connect_info::<std::net::SocketAddr>();
        let server = tokio::spawn(async move {
            axum::serve(listener, hooks).await.unwrap();
        });
        let worktree = tempfile::tempdir().unwrap();
        let id = sessions
            .start(WorkspaceId::random(), worktree.path(), "test-model")
            .await
            .unwrap();
        let terminal = lock(&store).session(id).unwrap().unwrap().body.terminal;
        let running = Self {
            store,
            terminals,
            _sessions: sessions,
            data,
            _worktree: worktree,
            server,
            id,
            terminal,
        };
        running.enter().await;
        running.until(SessionState::Working).await;
        running
    }

    async fn enter(&self) {
        let line = bytes::Bytes::from_static(b"\n");
        self.terminals.input(self.terminal, line).await.unwrap();
    }

    async fn until(&self, want: SessionState) {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let held = lock(&self.store).session(self.id).unwrap().unwrap();
            if held.body.state == want {
                return;
            }
            assert!(Instant::now() < until, "still {:?}", held.body.state);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

impl Drop for RunningClaude {
    fn drop(&mut self) {
        use std::io::Write as _;

        self.server.abort();
        let Ok(held) = std::fs::read_dir(self.data.path().join("terminals")) else {
            return;
        };
        for socket in held.flatten() {
            if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(socket.path()) {
                let _ = stream.write_all(&Request::Close.encode());
            }
        }
    }
}

fn built(name: &str) -> std::path::PathBuf {
    let exe = std::env::current_exe().unwrap();
    let deps = exe.parent().unwrap();
    let path = deps.parent().unwrap().join(name);
    assert!(path.exists(), "{} is not built", path.display());
    path
}

fn waited_long_enough() -> Instant {
    Instant::now().checked_sub(OFFLINE_AFTER).unwrap()
}

async fn made(
    coordinator: &Arc<Coordinator>,
    from: Option<MachineId>,
    edit: Edit,
) -> Result<Stamp, CoordinatorError> {
    coordinator
        .edit_from(from, waited_long_enough(), EditId::random(), edit)
        .await
}

fn said(made: Result<Stamp, CoordinatorError>) -> String {
    let error = made.unwrap_err();
    let shown = error.to_string();
    match NotOrdered::from(error) {
        NotOrdered::Refused(why) => assert_eq!(why, shown),
        other => panic!("not a refusal: {other:?}"),
    }
    shown
}

#[tokio::test]
async fn while_a_machine_cannot_run_codex_each_edit_that_adds_it_is_refused_in_one_sentence() {
    for (other, sentence) in [(Some(BELOW), OLDER), (None, NOT_KNOWN)] {
        let (_dir, coordinator) = acting_here(fleet(), other);
        let before = coordinator.held().await.unwrap();
        for edit in adding() {
            for from in [None, Some(id(B))] {
                let answer = said(made(&coordinator, from, edit.clone()).await);
                assert_eq!(answer, sentence, "{edit:?}");
            }
        }
        assert_eq!(coordinator.held().await.unwrap(), before);
    }
}

async fn refused_with_nothing_changed(
    coordinator: &Arc<Coordinator>,
    edits: Vec<Edit>,
    sentence: &str,
) {
    for (n, provider, kind, identity) in [
        (1, Provider::Claude, AccountKind::Subscription, claude()),
        (2, Provider::Claude, AccountKind::ApiKey, key()),
        (3, Provider::Codex, AccountKind::Subscription, chatgpt()),
        (4, Provider::Codex, AccountKind::ApiKey, key()),
    ] {
        let account = account_of(id(A), n, provider, kind, identity);
        hold(coordinator, account);
    }
    let claude = RunningClaude::start(coordinator).await;
    let now = || {
        let store = lock(&coordinator.store);
        (
            store.settings().unwrap(),
            store.accounts().unwrap(),
            store.session(claude.id).unwrap().unwrap(),
            store.terminal(claude.terminal).unwrap().unwrap(),
        )
    };
    let before = now();
    assert_eq!(before.1.len(), 4);
    assert_eq!(before.2.body.provider, Provider::Claude);

    for edit in edits {
        for from in [None, Some(id(B))] {
            let answer = said(made(coordinator, from, edit.clone()).await);
            assert_eq!(answer, sentence, "{edit:?}");
            assert_eq!(now(), before, "{edit:?}");
        }
    }

    claude.enter().await;
    claude.until(SessionState::Idle).await;
}

#[tokio::test]
async fn a_refused_edit_that_adds_codex_leaves_the_accounts_and_a_running_claude_session() {
    for (other, sentence) in [(Some(BELOW), OLDER), (None, NOT_KNOWN)] {
        let (_dir, coordinator) = acting_here(fleet(), other);
        refused_with_nothing_changed(&coordinator, adding(), sentence).await;
    }
}

#[tokio::test]
async fn a_machine_once_seen_at_the_constant_and_now_offline_refuses_nothing() {
    for edit in adding() {
        let (_dir, coordinator) = acting_here(fleet(), Some(AGENT_PROVIDERS_SINCE));
        let made = made(&coordinator, None, edit.clone()).await;
        assert!(made.is_ok(), "{edit:?}: {made:?}");
    }
}

#[tokio::test]
async fn disable_remove_clearing_codex_and_every_claude_edit_are_taken_in_every_fleet() {
    for other in [Some(BELOW), None, Some(AGENT_PROVIDERS_SINCE)] {
        for edit in taking_away().into_iter().chain(claudes()) {
            let (_dir, coordinator) = acting_here(fleet(), other);
            let made = made(&coordinator, None, edit.clone()).await;
            assert!(made.is_ok(), "{edit:?}: {made:?}");
        }
    }
}

#[tokio::test]
async fn a_copy_from_a_machine_below_the_constant_loses_no_codex_account() {
    for edit in taking_away() {
        let mut settings = fleet();
        settings.factory = None;
        let (_dir, coordinator) = acting_here(settings, Some(BELOW));
        made(&coordinator, None, edit.clone()).await.unwrap();
        let held = coordinator.held().await.unwrap();
        assert!(held.accounts.providers.contains_key(&Provider::Codex));

        let older = held.for_protocol(BELOW);
        assert!(!older.accounts.providers.contains_key(&Provider::Codex));
        assert_eq!(with_copy(&held, BELOW, older.clone()), held, "{edit:?}");

        let theirs = numbered(&older, &Edit::Priority { order: vec![id(B)] }, id(B));
        let merged = with_copy(&held, BELOW, theirs.clone());
        assert_eq!(merged.accounts, held.accounts, "{edit:?}");
        assert_eq!(merged.priority, theirs.priority);
        for key in CODEX_KEYS {
            let key = StampKey::Setting(key);
            assert_eq!(merged.stamps.get(&key), held.stamps.get(&key), "{edit:?}");
        }
        let back = merged.for_protocol(BELOW);
        assert_eq!(with_copy(&merged, BELOW, back), merged, "{edit:?}");
    }
}

#[test]
fn two_copies_that_have_seen_different_codex_edits_are_not_the_same() {
    let held = fleet();
    let mut other_seen = held.clone();
    other_seen.codex_seen.insert(id(A), 3);
    assert!(!same_settings(&held, &other_seen));
    assert!(!same_settings(&other_seen, &held));
}

#[test]
fn a_codex_edit_a_machine_below_the_constant_could_not_pass_on_is_not_counted_as_seen() {
    type Take = fn(&ProviderAccounts, Provider, IdentityKey) -> Edit;
    let disabling: Take = |held, provider, identity| Edit::SetDisabledAccounts {
        provider,
        disabled: held.disabled.iter().cloned().chain([identity]).collect(),
    };
    let removing: Take = |held, provider, identity| Edit::SetRemovedAccounts {
        provider,
        removed: held.removed.iter().cloned().chain([identity]).collect(),
    };
    let c = id(3);
    let start = fleet();
    for take in [disabling, removing] {
        for (provider, reported) in [(Provider::Codex, true), (Provider::Claude, false)] {
            let by = |held: &SharedSettings, who: &str, me: MachineId| {
                let accounts = &held.accounts.providers[&provider];
                let edit = take(accounts, provider, IdentityKey::new("key", who));
                (numbered(held, &edit, me), edit)
            };
            let (at_a, theirs) = by(&start, "ana", id(A));
            let at_b = merge(&start.for_protocol(BELOW), &at_a.for_protocol(BELOW));
            let at_c = with_copy(&start, BELOW, at_b.for_protocol(BELOW));
            let (acted, _) = by(&at_c, "bo", c);
            assert!(acted.seq > at_a.seq);

            for merged in [merge(&at_a, &acted), merge(&acted, &at_a)] {
                let item = merged.overwritten.get(theirs.key().setting());
                assert_eq!(item.is_some(), reported, "{theirs:?}");
                if let Some(item) = item {
                    let EditValue::Sets(lost) = theirs.value() else {
                        panic!("{theirs:?}");
                    };
                    assert_eq!(item.lost, Some(lost), "{theirs:?}");
                    assert_eq!(item.lost_stamp.by, id(A), "{theirs:?}");
                } else {
                    let held = serde_json::to_string(&merged.accounts).unwrap();
                    assert!(held.contains("key/ana") && held.contains("key/bo"));
                }
            }
        }
    }
}

#[tokio::test]
async fn an_edit_that_adds_codex_is_held_back_from_an_acting_machine_below_the_constant() {
    let settings = fleet();
    let (_dir, coordinator) = acting_here(settings.clone(), None);
    for edit in adding() {
        let held = Held::of(&settings, &edit);
        lock(&coordinator.speaks).insert(id(B), BELOW);
        assert_eq!(
            coordinator.uncarried(id(B), &edit, held),
            Some(BELOW),
            "{edit:?}"
        );
        assert_eq!(passed_on_refusal_of(&edit, id(B), BELOW, held), OLDER);
        for forwarded in [false, true] {
            let error = coordinator.held_back(&edit, id(B), BELOW, forwarded, held);
            assert_eq!(said(Err(error)), OLDER, "{edit:?}");
        }
        lock(&coordinator.speaks).insert(id(B), AGENT_PROVIDERS_SINCE);
        assert_eq!(coordinator.uncarried(id(B), &edit, held), None);
    }
    lock(&coordinator.speaks).insert(id(B), BELOW);
    for edit in taking_away().into_iter().chain(claudes()) {
        if CODEX_KEYS.contains(edit.key().setting()) {
            continue;
        }
        let held = Held::of(&settings, &edit);
        assert_eq!(coordinator.uncarried(id(B), &edit, held), None, "{edit:?}");
    }
}

#[tokio::test]
async fn an_edit_of_a_codex_setting_is_held_back_from_an_acting_machine_that_cannot_read_it() {
    let settings = fleet();
    let (_dir, coordinator) = acting_here(settings.clone(), None);
    let of_codex: Vec<Edit> = taking_away()
        .into_iter()
        .filter(|edit| CODEX_KEYS.contains(edit.key().setting()))
        .chain(CODEX_KEYS.map(|setting| Edit::Dismiss { setting }))
        .collect();
    assert_eq!(of_codex.len(), 11);
    for edit in of_codex {
        let held = Held::of(&settings, &edit);
        lock(&coordinator.speaks).insert(id(B), BELOW);
        assert_eq!(
            coordinator.uncarried(id(B), &edit, held),
            Some(BELOW),
            "{edit:?}"
        );
        for forwarded in [false, true] {
            let error = coordinator.held_back(&edit, id(B), BELOW, forwarded, held);
            assert_eq!(said(Err(error)), OLDER, "{edit:?}");
        }
        lock(&coordinator.speaks).insert(id(B), AGENT_PROVIDERS_SINCE);
        assert_eq!(coordinator.uncarried(id(B), &edit, held), None);
    }
    lock(&coordinator.speaks).insert(id(B), BELOW);
    let claudes = Edit::Dismiss {
        setting: SettingKey::AccountDisabled(Provider::Claude),
    };
    let held = Held::of(&settings, &claudes);
    assert_eq!(coordinator.uncarried(id(B), &claudes, held), None);
}

#[tokio::test]
async fn a_sentence_another_acting_machine_refused_with_reaches_the_person_as_it_is() {
    let (_dir, coordinator) = acting_here(fleet(), Some(BELOW));
    let refused = coordinator
        .edit_from(
            Some(id(B)),
            waited_long_enough(),
            EditId::random(),
            adding().remove(0),
        )
        .await;
    let told = outcome(refused).unwrap();
    assert_eq!(
        told,
        Outcome::RefusedInFull {
            sentence: OLDER.into(),
            conflict: true,
        }
    );
    let (_other_dir, asking) = alone();
    for conflict in [true, false] {
        let edit = EditId::random();
        let _waiting = asking.wait_on(edit);
        asking.sent_to(edit, id(A));
        asking.take_answer(
            edit,
            Outcome::RefusedInFull {
                sentence: OLDER.into(),
                conflict,
            },
        );
        let made = asking
            .run_edit(None, waited_long_enough(), edit, adding().remove(0))
            .await;
        assert!(
            matches!(
                &made,
                Err(CoordinatorError::RefusedInFull { conflict: told, .. })
                    if *told == conflict
            ),
            "{made:?}"
        );
        assert_eq!(said(made), OLDER);
    }
}

#[tokio::test(start_paused = true)]
async fn a_codex_edit_refused_once_stays_refused_when_it_is_sent_again() {
    async fn taken(coordinator: &Arc<Coordinator>, id: EditId) -> Option<Outcome> {
        let edit = adding().remove(0);
        Arc::clone(coordinator).take_edit(super::id(B), Some(id), edit);
        while !lock(&coordinator.queue).edits.is_empty() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        coordinator.refusal(id)
    }
    let (_dir, coordinator) = acting_here(fleet(), Some(BELOW));
    let refused = Outcome::RefusedInFull {
        sentence: OLDER.into(),
        conflict: true,
    };
    let again = EditId::random();
    assert_eq!(taken(&coordinator, again).await, Some(refused.clone()));
    lock(&coordinator.speaks).insert(id(B), AGENT_PROVIDERS_SINCE);
    assert_eq!(taken(&coordinator, again).await, Some(refused));
    let held = || lock(&coordinator.store).settings().unwrap();
    assert_eq!(held(), fleet());
    assert_eq!(taken(&coordinator, EditId::random()).await, None);
    assert_ne!(held(), fleet());
}

#[tokio::test]
async fn every_other_refusal_keeps_its_words() {
    let (_dir, coordinator) = acting_here(fleet(), Some(BELOW));
    let twice = Edit::SetAccountOrder {
        provider: Provider::Claude,
        order: vec![claude(), claude()],
    };
    assert_eq!(
        said(made(&coordinator, None, twice).await),
        format!(
            "the edit breaks a project rule: {} the order lists an account more than once",
            id(A)
        )
    );
    assert_eq!(
        coordinator.refused("could not store it").to_string(),
        format!("the edit was refused: {} could not store it", id(A))
    );
}

fn listing(protocol: Option<u16>) -> Edit {
    Edit::SetMachine {
        machine: Machine {
            id: id(0x77),
            name: "studio-mac".into(),
            address: "100.64.0.7".into(),
            key: Hex::default(),
        },
        protocol,
    }
}

async fn lists(coordinator: &Arc<Coordinator>, protocol: Option<u16>) -> bool {
    let before = coordinator.held().await.unwrap();
    match made(coordinator, None, listing(protocol)).await {
        Ok(_) => true,
        refused => {
            assert_eq!(said(refused), ADD_AGAIN);
            assert_eq!(coordinator.held().await.unwrap(), before);
            false
        }
    }
}

fn holding(provider: Provider, change: impl FnOnce(&mut ProviderAccounts)) -> SharedSettings {
    let mut settings = base();
    change(settings.accounts.providers.entry(provider).or_default());
    settings
}

fn account(coordinator: &Coordinator, kind: AccountKind, removed: bool) {
    hold(
        coordinator,
        AccountRecord {
            removed,
            ..account_of(coordinator.me, 9, Provider::Claude, kind, key())
        },
    );
}

fn account_of(
    owner: MachineId,
    n: u128,
    provider: Provider,
    kind: AccountKind,
    identity: IdentityKey,
) -> AccountRecord {
    AccountRecord {
        id: AccountId(uuid::Uuid::from_u128(n)),
        owner,
        provider,
        kind,
        identity,
        email: "tom".into(),
        plan: Plan::default(),
        directory: format!("/accounts/{n}"),
        default_login: false,
        status: AccountStatus::Ready,
        at_limit: None,
        removed: false,
    }
}

fn hold(coordinator: &Coordinator, account: AccountRecord) {
    let owner = coordinator.me;
    let mut store = lock(&coordinator.store);
    let version = store.own_next_factory_version().unwrap();
    let body = FactoryBody::Account(account);
    store
        .apply_factory(
            &FactoryRecord {
                owner,
                version,
                body,
            },
            owner,
        )
        .unwrap();
}

#[tokio::test]
async fn a_machine_below_is_not_listed_while_the_settings_hold_a_codex_account_or_a_key() {
    let mut held = Vec::new();
    for (provider, identity) in codex_accounts() {
        let one = identity.clone();
        held.push(holding(provider, |accounts| accounts.order.push(one)));
        let one = identity.clone();
        held.push(holding(provider, |accounts| {
            accounts.disabled.insert(one);
        }));
        held.push(holding(provider, |accounts| {
            accounts.removed.insert(identity);
        }));
    }
    for settings in held {
        for protocol in [Some(BELOW), None] {
            let (_dir, coordinator) = acting_here(settings.clone(), Some(BELOW));
            assert!(!lists(&coordinator, protocol).await, "{settings:?}");
        }
        let (_dir, coordinator) = acting_here(settings, Some(BELOW));
        assert!(lists(&coordinator, Some(AGENT_PROVIDERS_SINCE)).await);
    }
}

#[tokio::test]
async fn a_machine_below_is_not_listed_while_a_key_or_an_endpoint_is_not_removed() {
    for (kind, removed, listed) in [
        (AccountKind::ApiKey, false, false),
        (AccountKind::Endpoint, false, false),
        (AccountKind::ApiKey, true, true),
        (AccountKind::Endpoint, true, true),
        (AccountKind::Subscription, false, true),
    ] {
        for protocol in [Some(BELOW), None] {
            let (_dir, coordinator) = acting_here(base(), Some(BELOW));
            account(&coordinator, kind, removed);
            assert_eq!(
                lists(&coordinator, protocol).await,
                listed,
                "{kind:?}, removed {removed}"
            );
        }
    }
}

#[tokio::test]
async fn a_machine_below_is_listed_while_the_fleet_holds_only_claude_accounts() {
    let settings = holding(Provider::Claude, |accounts| {
        accounts.order.push(claude());
        accounts.disabled.insert(claude());
        accounts.removed.insert(claude());
    });
    for protocol in [Some(BELOW), Some(RELAY_TURNS_SINCE), None] {
        let (_dir, coordinator) = acting_here(settings.clone(), Some(BELOW));
        assert!(lists(&coordinator, protocol).await);
    }
}

mod seats {
    use foundry_proto::messages::CODEX_SEATS_OPEN_SINCE;
    use foundry_proto::settings::{CouncilSeat, CouncilSettings};

    use super::*;

    const BELOW_SEATS: u16 = CODEX_SEATS_OPEN_SINCE - 1;

    fn on(model: &str, effort: &str) -> CouncilSeat {
        CouncilSeat {
            agent: None,
            model: Some("opus".into()),
            effort: None,
            codex: Some(AgentModel {
                model: model.into(),
                effort: effort.into(),
            }),
            account: None,
        }
    }

    fn claude_seat() -> CouncilSeat {
        CouncilSeat {
            model: Some("sonnet".into()),
            ..CouncilSeat::default()
        }
    }

    fn set(settings: CouncilSettings) -> Edit {
        Edit::SetCouncil {
            settings,
            keeps: foundry_proto::settings::KeptCouncil::default(),
        }
    }

    fn one(seat: CouncilSeat) -> CouncilSettings {
        CouncilSettings::default().with(foundry_proto::settings::CouncilLens::Intent, seat)
    }

    fn stored(council: CouncilSettings) -> SharedSettings {
        let mut settings = base();
        settings.council = council;
        settings
    }

    fn setting() -> Vec<Edit> {
        vec![
            set(one(on("gpt-5.4", "high"))),
            set(one(on("gpt-5.5", "low"))),
            set(one(on("gpt-5.5", "high")).with(
                foundry_proto::settings::CouncilLens::Correctness,
                on("gpt-5.5", "high"),
            )),
            set(CouncilSettings::default().with(
                foundry_proto::settings::CouncilLens::ShippingRisk,
                on("gpt-5.5", "high"),
            )),
        ]
    }

    fn clearing() -> Vec<Edit> {
        vec![
            set(CouncilSettings::default()),
            set(one(claude_seat())),
            Edit::Dismiss {
                setting: SettingKey::Council,
            },
        ]
    }

    #[tokio::test]
    async fn a_seat_is_not_set_to_codex_while_a_machine_cannot_run_a_codex_seat() {
        let held = one(on("gpt-5.5", "high"));
        for (other, sentence) in [
            (Some(BELOW_SEATS), OLDER),
            (Some(BELOW), OLDER),
            (None, NOT_KNOWN),
        ] {
            let (_dir, coordinator) = acting_here(stored(held.clone()), other);
            let before = coordinator.held().await.unwrap();
            for edit in setting() {
                for from in [None, Some(id(B))] {
                    let answer = said(made(&coordinator, from, edit.clone()).await);
                    assert_eq!(answer, sentence, "{edit:?}");
                }
            }
            assert_eq!(coordinator.held().await.unwrap(), before);
        }
        for edit in setting() {
            let (_dir, coordinator) =
                acting_here(stored(held.clone()), Some(CODEX_SEATS_OPEN_SINCE));
            made(&coordinator, None, edit.clone()).await.unwrap();
            let now = coordinator.held().await.unwrap();
            assert_eq!(set(now.council), edit);
        }
    }

    #[tokio::test]
    async fn a_refused_seat_leaves_the_settings_the_accounts_and_a_running_claude_session() {
        for (other, sentence) in [(Some(BELOW_SEATS), OLDER), (None, NOT_KNOWN)] {
            let mut settings = fleet();
            settings.council = one(on("gpt-5.5", "high"));
            let (_dir, coordinator) = acting_here(settings, other);
            refused_with_nothing_changed(&coordinator, setting(), sentence).await;
        }
    }

    #[tokio::test]
    async fn clearing_a_seats_codex_and_saving_what_is_stored_are_taken_in_every_fleet() {
        let held = one(on("gpt-5.5", "high"));
        let kept = set(held.clone().with(
            foundry_proto::settings::CouncilLens::Correctness,
            claude_seat(),
        ));
        for other in [Some(BELOW_SEATS), Some(BELOW), None] {
            for edit in clearing().into_iter().chain([kept.clone()]) {
                let (_dir, coordinator) = acting_here(stored(held.clone()), other);
                made(&coordinator, None, edit).await.unwrap();
            }
        }
    }

    #[tokio::test]
    async fn a_codex_seat_is_never_passed_on_to_an_acting_machine_below_the_constant() {
        let settings = stored(one(on("gpt-5.5", "high")));
        let (_dir, coordinator) = acting_here(settings.clone(), None);
        for edit in setting() {
            let held = Held::of(&settings, &edit);
            for speaks in [BELOW, AGENT_PROVIDERS_SINCE, BELOW_SEATS] {
                lock(&coordinator.speaks).insert(id(B), speaks);
                assert_eq!(
                    coordinator.uncarried(id(B), &edit, held),
                    Some(speaks),
                    "{edit:?}"
                );
                for forwarded in [false, true] {
                    let error = coordinator.held_back(&edit, id(B), speaks, forwarded, held);
                    assert_eq!(said(Err(error)), OLDER, "{edit:?}");
                }
            }
            lock(&coordinator.speaks).insert(id(B), CODEX_SEATS_OPEN_SINCE);
            assert_eq!(coordinator.uncarried(id(B), &edit, held), None);
        }
        lock(&coordinator.speaks).insert(id(B), BELOW);
        for edit in clearing() {
            let held = Held::of(&settings, &edit);
            assert_eq!(coordinator.uncarried(id(B), &edit, held), None, "{edit:?}");
        }
    }

    #[tokio::test]
    async fn a_save_that_keeps_a_codex_seat_goes_only_where_the_seat_can_be_read() {
        let settings = stored(one(on("gpt-5.5", "high")));
        let (_dir, coordinator) = acting_here(settings.clone(), None);
        let kept = set(settings.council.clone().with(
            foundry_proto::settings::CouncilLens::Correctness,
            claude_seat(),
        ));
        let held = Held::of(&settings, &kept);
        lock(&coordinator.speaks).insert(id(B), BELOW);
        assert_eq!(coordinator.uncarried(id(B), &kept, held), Some(BELOW));
        let error = coordinator.held_back(&kept, id(B), BELOW, false, held);
        assert_eq!(said(Err(error)), OLDER);
        lock(&coordinator.speaks).insert(id(B), AGENT_PROVIDERS_SINCE);
        assert_eq!(coordinator.uncarried(id(B), &kept, held), None);
    }

    #[tokio::test]
    async fn a_machine_below_is_not_listed_while_a_seat_has_codex() {
        for council in [
            one(on("gpt-5.5", "high")),
            CouncilSettings::default().with(
                foundry_proto::settings::CouncilLens::Correctness,
                on("gpt-5.5", "high"),
            ),
            CouncilSettings::default().with(
                foundry_proto::settings::CouncilLens::ShippingRisk,
                on("gpt-5.5", "high"),
            ),
        ] {
            for protocol in [Some(BELOW_SEATS), Some(BELOW), None] {
                let (_dir, coordinator) = acting_here(stored(council.clone()), Some(BELOW));
                assert!(!lists(&coordinator, protocol).await, "{council:?}");
            }
            let (_dir, coordinator) = acting_here(stored(council), Some(BELOW));
            assert!(lists(&coordinator, Some(CODEX_SEATS_OPEN_SINCE)).await);
        }
        let (_dir, coordinator) = acting_here(stored(one(claude_seat())), Some(BELOW));
        assert!(lists(&coordinator, Some(BELOW)).await);
    }
}

mod codex_builds;
mod codex_seats_open;
mod council_members;
mod multi_provider_seats;
