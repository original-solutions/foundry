//! Listing a machine that used a join code the add route (`POST /api/machines/add`) made, for
//! the join route ([`crate::join::router`]): through the acting coordinator, as every machine
//! list change is, when no other machine has its name or its address and the relay floor does
//! not refuse its protocol. It sits apart so the join route does not depend on the API layer.

use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use foundry_proto::settings::{Machine, SharedSettings};
use futures::future::BoxFuture;

use crate::store::{Store, StoreError};
use crate::sync::on_store;

pub trait Listing: Send + Sync + 'static {
    fn relay_refusal(
        &self,
        store: &Store,
        held: &SharedSettings,
        name: &str,
        protocol: Option<u16>,
    ) -> Result<Option<String>, StoreError>;
    fn codex_refusal(
        &self,
        store: &Store,
        held: &SharedSettings,
        name: &str,
        protocol: Option<u16>,
    ) -> Result<Option<String>, StoreError>;
    fn set_machine(
        &self,
        machine: Machine,
        protocol: Option<u16>,
    ) -> BoxFuture<'_, Result<(), String>>;
}

/// Lists a machine that used a code the add route made, for the join route.
#[derive(Clone)]
pub struct Lister {
    coordinator: Arc<dyn Listing>,
    store: Arc<Mutex<Store>>,
}

impl Lister {
    pub fn new(coordinator: Arc<dyn Listing>, store: Arc<Mutex<Store>>) -> Self {
        Self { coordinator, store }
    }

    /// Lists `machine`, which used a code, and says once the edit is numbered. A list holding it
    /// is left as it is, so a join sent again after a lost answer finds it there. An unreadable
    /// list or factory records, a `protocol` that relay turns or the fleet's Codex accounts and
    /// keys rule out, another machine with its name or address, or a failed edit gives why,
    /// which is warned. The code is never logged.
    pub async fn list(&self, machine: Machine, protocol: Option<u16>) -> Result<(), String> {
        let id = machine.id;
        let held = on_store(&self.store, |store| store.settings())
            .await
            .map_err(|error| format!("the machine list could not be read: {error}"))?;
        if held.machine(id).is_some() {
            return Ok(());
        }
        let refusal = {
            let (held, coordinator, name) =
                (held.clone(), self.coordinator.clone(), machine.name.clone());
            on_store(&self.store, move |store| {
                match coordinator.relay_refusal(store, &held, &name, protocol)? {
                    Some(why) => Ok(Some(why)),
                    None => coordinator.codex_refusal(store, &held, &name, protocol),
                }
            })
            .await
            .map_err(|error| format!("the factory records could not be read: {error}"))?
        };
        if let Some(why) = refusal {
            tracing::warn!("machine {id} used a code to join, but {why}");
            return Err(why);
        }
        let wanted = machine.name.trim().to_lowercase();
        let address = machine.address.trim();
        let at_address = |m: &Machine| {
            address
                .parse::<IpAddr>()
                .map_or(m.address.trim() == address, |ip| {
                    has_address(&m.address, ip)
                })
        };
        if let Some(other) = held
            .machines
            .iter()
            .find(|m| at_address(m) || m.name.trim().to_lowercase() == wanted)
        {
            // A rename keeps the address, so a machine at that address has to be removed.
            let way_out = if at_address(other) {
                "remove that machine with Remove from fleet on another machine's machines board, \
                 then run the command again"
            } else {
                "rename that machine first"
            };
            let why = format!(
                "{:?} at {} is already in the machine list, so the machine is not listed as {:?} \
                 at {}; {way_out}",
                other.name, other.address, machine.name, machine.address
            );
            tracing::warn!("machine {id} used a code to join, but {why}");
            return Err(why);
        }
        self.coordinator
            .set_machine(machine, protocol)
            .await
            .inspect_err(|error| {
                tracing::warn!(
                    "machine {id} used a code to join, but it could not be listed: {error}"
                );
            })
    }
}

/// Whether a listed `address` is `ip`: compared as an IP when it parses as one, else as text.
pub(crate) fn has_address(address: &str, ip: IpAddr) -> bool {
    let address = address.trim();
    address
        .parse::<IpAddr>()
        .map_or_else(|_| address == ip.to_string(), |listed| listed == ip)
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::net::IpAddr;
    use std::sync::{Arc, Mutex};

    use foundry_proto::ids::MachineId;
    use foundry_proto::messages::PROTOCOL;
    use foundry_proto::settings::{Machine, SharedSettings};
    use futures::future::BoxFuture;

    use super::*;
    use crate::coordinator::Coordinator;
    use crate::store::Store;
    use crate::sync::{Conn, Dialer, Peers};
    use crate::test_log::Logged;
    use foundry_proto::hex::Hex;

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
            Box::pin(async { Err(io::Error::other("no peers in these tests")) })
        }
    }

    /// A machine listed as `personal-mac` that acts alone, holding `others` beside itself, and
    /// its lister.
    struct Listed {
        _data: tempfile::TempDir,
        store: Arc<Mutex<Store>>,
        lister: Lister,
    }

    impl Listed {
        fn new(others: &[Machine]) -> Self {
            Self::with(others, |_| {})
        }

        fn with(others: &[Machine], change: impl FnOnce(&mut SharedSettings)) -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.machines
                .push(machine(me, "personal-mac", "100.64.0.1"));
            held.machines.extend(others.iter().cloned());
            held.priority = vec![me];
            change(&mut held);
            store.apply_settings(held).unwrap();
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let lister = Lister::new(coordinator, store.clone());
            Self {
                _data: data,
                store,
                lister,
            }
        }

        fn settings(&self) -> SharedSettings {
            self.store.lock().unwrap().settings().unwrap()
        }

        fn held(&self, id: MachineId) -> Option<Machine> {
            self.settings().machines.into_iter().find(|m| m.id == id)
        }
    }

    fn machine(id: MachineId, name: &str, address: &str) -> Machine {
        Machine {
            id,
            name: name.into(),
            address: address.into(),
            key: Hex::default(),
        }
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[tokio::test]
    async fn a_machine_the_list_does_not_hold_is_listed_as_it_comes() {
        let listed = Listed::new(&[]);
        let joining = Machine {
            key: Hex::of(&[0xab; 32]),
            ..machine(MachineId::random(), "trilogy-mac", "100.64.0.2")
        };

        listed
            .lister
            .list(joining.clone(), Some(PROTOCOL))
            .await
            .unwrap();

        assert_eq!(listed.held(joining.id), Some(joining));
    }

    #[tokio::test]
    async fn a_machine_the_list_holds_is_left_as_it_is() {
        let id = MachineId::random();
        let held = machine(id, "trilogy-mac", "100.64.0.2");
        let listed = Listed::new(std::slice::from_ref(&held));
        let seq = listed.settings().seq;

        listed
            .lister
            .list(machine(id, "renamed-mac", "100.64.0.9"), Some(PROTOCOL))
            .await
            .unwrap();

        assert_eq!(listed.held(id), Some(held));
        assert_eq!(listed.settings().seq, seq, "nothing was sent");
    }

    #[tokio::test]
    async fn a_name_another_machine_has_in_any_case_or_spacing_is_refused_naming_it() {
        let other = machine(MachineId::random(), "Trilogy-Mac", "100.64.0.2");
        let listed = Listed::new(std::slice::from_ref(&other));
        let joining = machine(MachineId::random(), " TRILOGY-mac ", "100.64.0.3");
        let logged = Logged::default();
        let _capture = logged.capture();

        let why = listed
            .lister
            .list(joining.clone(), Some(PROTOCOL))
            .await
            .unwrap_err();

        assert!(why.contains("\"Trilogy-Mac\" at 100.64.0.2"), "{why}");
        assert!(why.contains("rename that machine first"), "{why}");
        assert_eq!(listed.held(joining.id), None);
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains(&joining.id.to_string()),
            "{warnings:?}"
        );
        assert!(warnings[0].contains("Trilogy-Mac"), "{warnings:?}");
    }

    #[tokio::test]
    async fn an_address_another_machine_has_is_refused_naming_it() {
        let other = machine(MachineId::random(), "trilogy-mac", " fd7a:115c:a1e0:0::2 ");
        let listed = Listed::new(std::slice::from_ref(&other));
        let joining = machine(MachineId::random(), "studio-mac", "fd7a:115c:a1e0::2");
        let logged = Logged::default();
        let _capture = logged.capture();

        let why = listed
            .lister
            .list(joining.clone(), Some(PROTOCOL))
            .await
            .unwrap_err();

        assert!(why.contains("\"trilogy-mac\""), "{why}");
        assert!(
            why.contains("remove that machine with Remove from fleet"),
            "{why}"
        );
        assert!(!why.contains("cannot be removed"), "{why}");
        assert_eq!(listed.held(joining.id), None);
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains(&joining.id.to_string()),
            "{warnings:?}"
        );
        assert!(warnings[0].contains("trilogy-mac"), "{warnings:?}");
    }

    mod relay_floor {
        use foundry_proto::factory::{
            FactoryBody, FactoryRecord, HostKind, HostRun, HostRunBody, HostSettings, RunEvent,
            RunId, TurnMode, VimsRun, VimsSettings,
        };
        use foundry_proto::ids::ProjectId;
        use foundry_proto::messages::{HOST_SESSIONS_SINCE, RELAY_TURNS_SINCE};
        use foundry_proto::settings::Project;

        use super::*;

        const REPO: &str = "Trilogy-Care/portal";

        fn relay_on(held: &mut SharedSettings) {
            held.host.insert(
                HostKind::Vims,
                HostSettings::Vims(VimsSettings {
                    relay: true,
                    login: "tomkaczocha".into(),
                    ..VimsSettings::default()
                }),
            );
        }

        fn with_portal(held: &mut SharedSettings) {
            held.projects.push(Project {
                id: ProjectId(uuid::Uuid::from_u128(0x90)),
                name: "portal".into(),
                repo: format!("https://github.com/{REPO}"),
                login: None,
            });
        }

        fn run() -> RunId {
            RunId::new(REPO, 9, 1).unwrap()
        }

        fn put(listed: &Listed, body: FactoryBody) {
            let mut store = listed.store.lock().unwrap();
            let me = store.settings().unwrap().priority[0];
            let version = store.own_next_factory_version().unwrap();
            store
                .apply_factory(
                    &FactoryRecord {
                        owner: me,
                        version,
                        body,
                    },
                    me,
                )
                .unwrap();
        }

        fn event(listed: &Listed, event: &str, data: serde_json::Value) {
            put(
                listed,
                FactoryBody::RunEvent(RunEvent {
                    run: run(),
                    generation: 1,
                    ts: "2026-12-05T10:00:00.000Z".into(),
                    ms: 0,
                    event: event.into(),
                    data,
                    cause: None,
                }),
            );
        }

        fn claimed_in(listed: &Listed, mode: TurnMode) {
            event(
                listed,
                "claimed",
                serde_json::json!({"machine": "vims", "github_user": "tomkaczocha"}),
            );
            if mode == TurnMode::Relay {
                event(
                    listed,
                    "step_changed",
                    serde_json::json!({"step": "turn-mode relay"}),
                );
            }
        }

        fn relay_run(listed: &Listed, mode: TurnMode) {
            claimed_in(listed, mode);
            put(
                listed,
                FactoryBody::HostRun(HostRun {
                    run: run(),
                    generation: 1,
                    body: HostRunBody::Vims(VimsRun {
                        turn_mode: mode,
                        ..VimsRun::default()
                    }),
                }),
            );
        }

        fn finished(listed: &Listed) {
            event(listed, "finished", serde_json::json!({}));
        }

        fn joining() -> Machine {
            machine(MachineId::random(), "studio-mac", "100.64.0.7")
        }

        async fn below_is_listed(listed: &Listed) -> bool {
            let joining = joining();
            let answer = listed
                .lister
                .list(joining.clone(), Some(HOST_SESSIONS_SINCE))
                .await;
            assert_eq!(answer.is_ok(), listed.held(joining.id).is_some());
            answer.is_ok()
        }

        #[tokio::test]
        async fn a_machine_below_relay_turns_since_is_not_added_while_relay_is_on() {
            let listed = Listed::with(&[], relay_on);
            let joining = joining();
            let why = listed
                .lister
                .list(joining.clone(), Some(HOST_SESSIONS_SINCE))
                .await
                .unwrap_err();
            assert!(
                why.contains(&format!(
                    "protocol {HOST_SESSIONS_SINCE}, below {RELAY_TURNS_SINCE}"
                )),
                "{why}"
            );
            assert_eq!(listed.held(joining.id), None);
        }

        #[tokio::test]
        async fn a_join_that_names_no_protocol_is_read_as_below_relay_turns_since() {
            let listed = Listed::with(&[], relay_on);
            let joining = joining();
            let why = listed.lister.list(joining.clone(), None).await.unwrap_err();
            assert!(why.contains(&format!("below {RELAY_TURNS_SINCE}")), "{why}");
            assert_eq!(listed.held(joining.id), None);
        }

        #[tokio::test]
        async fn a_machine_that_speaks_relay_turns_since_is_added_while_relay_is_on() {
            let listed = Listed::with(&[], relay_on);
            let joining = joining();
            listed
                .lister
                .list(joining.clone(), Some(RELAY_TURNS_SINCE))
                .await
                .unwrap();
            assert!(listed.held(joining.id).is_some());
        }

        #[tokio::test]
        async fn a_machine_below_is_added_with_relay_off_and_no_relay_run() {
            let listed = Listed::with(&[], with_portal);
            relay_run(&listed, TurnMode::Headless);
            assert!(below_is_listed(&listed).await);
        }

        #[tokio::test]
        async fn a_machine_below_is_not_added_while_a_relay_run_has_not_ended_with_relay_off() {
            let listed = Listed::with(&[], with_portal);
            relay_run(&listed, TurnMode::Relay);
            assert!(!below_is_listed(&listed).await);
        }

        #[tokio::test]
        async fn a_machine_below_is_not_added_while_a_relay_claim_has_no_workspace_yet() {
            let listed = Listed::with(&[], with_portal);
            claimed_in(&listed, TurnMode::Relay);
            assert!(!below_is_listed(&listed).await);
        }

        #[tokio::test]
        async fn a_machine_below_is_not_added_while_a_relay_run_is_at_pr_open() {
            let listed = Listed::with(&[], with_portal);
            relay_run(&listed, TurnMode::Relay);
            event(
                &listed,
                "state_changed",
                serde_json::json!({"from": "building", "to": "pr-open"}),
            );
            event(
                &listed,
                "pr_opened",
                serde_json::json!({"pr_url": "https://github.com/Trilogy-Care/portal/pull/12"}),
            );
            assert!(!below_is_listed(&listed).await);
        }

        #[tokio::test]
        async fn a_machine_below_is_added_once_every_relay_run_has_ended() {
            let listed = Listed::with(&[], with_portal);
            relay_run(&listed, TurnMode::Relay);
            finished(&listed);
            assert!(below_is_listed(&listed).await);
        }

        #[tokio::test]
        async fn a_machine_below_is_not_added_while_the_factory_records_cannot_be_read() {
            let listed = Listed::with(&[], with_portal);
            rusqlite::Connection::open(listed._data.path().join("foundry.db"))
                .unwrap()
                .execute_batch("DROP TABLE factory_records")
                .unwrap();
            let joining = joining();
            let why = listed
                .lister
                .list(joining.clone(), Some(HOST_SESSIONS_SINCE))
                .await
                .unwrap_err();
            assert!(
                why.starts_with("the factory records could not be read"),
                "{why}"
            );
            assert_eq!(listed.held(joining.id), None);
        }

        #[tokio::test]
        async fn a_current_machine_is_added_while_the_factory_records_cannot_be_read() {
            let listed = Listed::with(&[], with_portal);
            rusqlite::Connection::open(listed._data.path().join("foundry.db"))
                .unwrap()
                .execute_batch("DROP TABLE factory_records")
                .unwrap();
            let joining = joining();
            listed
                .lister
                .list(joining.clone(), Some(foundry_proto::messages::PROTOCOL))
                .await
                .unwrap();
            assert!(listed.held(joining.id).is_some());
        }
    }

    #[test]
    fn a_listed_address_is_compared_as_an_ip_when_it_parses_and_as_text_when_not() {
        assert!(has_address(" 100.64.0.2 ", ip("100.64.0.2")));
        assert!(has_address("fd7a:115c:a1e0:0::2", ip("fd7a:115c:a1e0::2")));
        assert!(!has_address("100.64.0.3", ip("100.64.0.2")));
        assert!(!has_address("trilogy-mac", ip("100.64.0.2")));
    }

    mod agent_providers {
        use foundry_proto::factory::{IdentityKey, Provider};
        use foundry_proto::messages::AGENT_PROVIDERS_SINCE;

        use super::*;

        fn with_codex(held: &mut SharedSettings) {
            held.accounts
                .providers
                .entry(Provider::Codex)
                .or_default()
                .removed
                .insert(IdentityKey::new("chatgpt", "tom"));
        }

        #[tokio::test]
        async fn a_join_by_code_of_a_machine_below_is_answered_with_the_sentence_and_nothing_else()
        {
            for protocol in [Some(AGENT_PROVIDERS_SINCE - 1), None] {
                let listed = Listed::with(&[], with_codex);
                let joining = machine(MachineId::random(), "studio-mac", "100.64.0.7");
                let seq = listed.settings().seq;
                let why = listed
                    .lister
                    .list(joining.clone(), protocol)
                    .await
                    .unwrap_err();
                assert_eq!(
                    why,
                    "studio-mac runs an older Foundry. Update it, then add it again."
                );
                assert_eq!(listed.held(joining.id), None);
                assert_eq!(listed.settings().seq, seq);
            }
        }

        #[tokio::test]
        async fn a_join_by_code_of_a_machine_below_is_refused_before_its_name_is_compared() {
            let there = machine(MachineId::random(), "studio-mac", "100.64.0.3");
            let listed = Listed::with(&[there], with_codex);
            let why = listed
                .lister
                .list(
                    machine(MachineId::random(), "studio-mac", "100.64.0.7"),
                    Some(AGENT_PROVIDERS_SINCE - 1),
                )
                .await
                .unwrap_err();
            assert_eq!(
                why,
                "studio-mac runs an older Foundry. Update it, then add it again."
            );
        }

        #[tokio::test]
        async fn a_join_by_code_is_listed_at_the_constant_or_while_the_fleet_holds_no_codex() {
            for (listed, protocol) in [
                (Listed::with(&[], with_codex), AGENT_PROVIDERS_SINCE),
                (Listed::new(&[]), AGENT_PROVIDERS_SINCE - 1),
            ] {
                let joining = machine(MachineId::random(), "studio-mac", "100.64.0.7");
                listed
                    .lister
                    .list(joining.clone(), Some(protocol))
                    .await
                    .unwrap();
                assert!(listed.held(joining.id).is_some());
            }
        }
    }
}
