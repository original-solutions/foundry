use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, AgentCan, AgentHeld, AgentModel, ClaudeCode,
    GatewayKeys, GatewayUrlSource, IdentityKey, KeysMode, MachineHeld, Plan, Provider, SessionKeys,
};
use foundry_proto::ids::AccountId;
use foundry_proto::record::{MachineSample, Record};
use foundry_proto::settings::{Machine, SeatAgent};

use super::*;
use crate::factory::worker::StoreView;

struct Fleet {
    settings: SharedSettings,
    machines: Vec<(MachineId, MachineHeld, bool)>,
    accounts: Vec<AccountRecord>,
}

impl Fleet {
    fn new() -> Self {
        Self {
            settings: SharedSettings::default(),
            machines: Vec::new(),
            accounts: Vec::new(),
        }
    }

    fn machine(&mut self, name: &str, held: MachineHeld) -> MachineId {
        let id = self.unlisted(held);
        self.settings.machines.push(Machine {
            id,
            name: name.to_owned(),
            address: format!("http://{name}:4400"),
            key: Default::default(),
        });
        id
    }

    fn unlisted(&mut self, held: MachineHeld) -> MachineId {
        let id = MachineId::random();
        self.machines.push((id, held, true));
        id
    }

    fn account(
        &mut self,
        owner: MachineId,
        provider: Provider,
        email: &str,
        status: AccountStatus,
    ) -> IdentityKey {
        self.of_kind(owner, provider, AccountKind::Subscription, email, status)
    }

    fn of_kind(
        &mut self,
        owner: MachineId,
        provider: Provider,
        kind: AccountKind,
        email: &str,
        status: AccountStatus,
    ) -> IdentityKey {
        let id = AccountId::random();
        let identity = IdentityKey::new("org", email);
        self.accounts.push(AccountRecord {
            id,
            owner,
            provider,
            kind,
            identity: identity.clone(),
            email: email.to_owned(),
            plan: Plan::default(),
            directory: format!("/accounts/{id}"),
            default_login: false,
            status,
            at_limit: None,
            removed: false,
        });
        identity
    }

    fn view(&self) -> StoreView {
        let mut view = StoreView::builder();
        for (id, held, online) in &self.machines {
            view = view.held(*id, held.clone());
            if *online {
                view = view.online(*id);
            }
        }
        for record in &self.accounts {
            view = view.account(record.clone());
        }
        view.build()
    }

    fn ready(&self, list: &[CouncilSeat]) -> Vec<MachineId> {
        lacking_nothing(list, &self.settings, &self.view())
    }

    fn answers(&self, members: &[CouncilSeat]) -> bool {
        cannot_answer(members, &self.settings, &self.view()).is_none()
    }
}

fn lacking_nothing(
    list: &[CouncilSeat],
    settings: &SharedSettings,
    view: &StoreView,
) -> Vec<MachineId> {
    let list = wanted(list);
    settings
        .machines
        .iter()
        .map(|listed| listed.id)
        .filter(|id| missing_on(&list, settings, view, *id).is_empty())
        .collect()
}

fn can(provider: Provider) -> AgentHeld {
    AgentHeld {
        provider,
        version: Some("9.0.0".into()),
        models: Vec::new(),
        seat: AgentCan {
            can: true,
            why: None,
            account_only: false,
        },
        build: AgentCan::default(),
        signed_in: None,
        accounts: false,
    }
}

fn cannot(provider: Provider, why: &str) -> AgentHeld {
    AgentHeld {
        seat: AgentCan {
            can: false,
            why: Some(why.to_owned()),
            account_only: false,
        },
        ..can(provider)
    }
}

fn runs(agents: Vec<AgentHeld>) -> MachineHeld {
    MachineHeld {
        claude: Some(ClaudeCode {
            version: Some("9.0.0".into()),
        }),
        agents,
        sandbox: Some(true),
        ..MachineHeld::default()
    }
}

fn gateway(url: GatewayUrlSource, key: bool, management: bool) -> Option<GatewayKeys> {
    Some(GatewayKeys {
        key,
        management,
        url,
    })
}

fn behind_a_gateway(agents: Vec<AgentHeld>) -> MachineHeld {
    MachineHeld {
        gateway: gateway(GatewayUrlSource::Stored, true, false),
        ..runs(agents)
    }
}

fn claude(model: &str) -> CouncilSeat {
    CouncilSeat {
        model: Some(model.to_owned()),
        ..CouncilSeat::default()
    }
}

fn codex(model: &str) -> CouncilSeat {
    CouncilSeat {
        codex: Some(AgentModel {
            model: model.to_owned(),
            effort: "high".into(),
        }),
        ..CouncilSeat::default()
    }
}

fn on(provider: Provider, model: &str) -> CouncilSeat {
    CouncilSeat {
        agent: Some(SeatAgent {
            provider,
            model: model.to_owned(),
            effort: Some("high".into()),
        }),
        ..CouncilSeat::default()
    }
}

mod missing {
    use super::*;

    impl Fleet {
        fn lacks(&self, list: &[CouncilSeat]) -> Option<String> {
            not_ready(&wanted(list), &self.settings, &self.view())
        }

        fn at_limit(&self, machine: MachineId, list: &[CouncilSeat]) -> Vec<String> {
            at_limit_on(&wanted(list), &self.settings, &self.view(), machine)
        }
    }

    #[test]
    fn a_list_that_is_ready_lacks_nothing() {
        let mut fleet = Fleet::new();
        fleet.machine("mac", behind_a_gateway(Vec::new()));
        fleet.machine("vps", runs(Vec::new()));
        assert_eq!(fleet.lacks(&[claude("opus")]), None);
    }

    #[test]
    fn an_agent_no_machine_has_is_named() {
        let mut fleet = Fleet::new();
        fleet.machine("mac", behind_a_gateway(Vec::new()));
        let lacks = fleet.lacks(&[claude("opus"), codex("gpt-5.5")]).unwrap();
        assert!(lacks.contains("Codex"), "{lacks}");
    }

    #[test]
    fn an_entry_with_no_account_and_no_gateway_is_named() {
        let mut fleet = Fleet::new();
        fleet.machine("mac", runs(Vec::new()));
        assert_eq!(
            fleet.lacks(&[claude("opus")]).as_deref(),
            Some("no gateway and no Claude account signed in")
        );
    }

    #[test]
    fn a_fleet_with_no_machine_says_so() {
        assert_eq!(
            Fleet::new().lacks(&[claude("opus")]).as_deref(),
            Some("no machine is listed")
        );
    }

    #[test]
    fn an_account_at_its_limit_is_not_missing_and_is_waited_for() {
        let mut fleet = Fleet::new();
        let mac = fleet.machine("mac", runs(Vec::new()));
        fleet.account(mac, Provider::Claude, "a@b.dev", AccountStatus::AtLimit);
        let seat = claude("opus");
        assert_eq!(fleet.lacks(std::slice::from_ref(&seat)), None);
        assert_eq!(fleet.at_limit(mac, &[seat]), ["a@b.dev is At limit"]);
        let gated = fleet.machine("vps", behind_a_gateway(Vec::new()));
        fleet.account(gated, Provider::Claude, "a@b.dev", AccountStatus::AtLimit);
        assert!(fleet.at_limit(gated, &[claude("opus")]).is_empty());
    }
}

mod answering {
    use super::*;

    fn one_machine() -> Fleet {
        let mut fleet = Fleet::new();
        fleet.settings.factory.get_or_insert_default().model = "opus".into();
        fleet.machine("mac", behind_a_gateway(Vec::new()));
        fleet
    }

    #[test]
    fn no_member_and_one_member_cannot_answer() {
        let fleet = one_machine();
        assert!(!fleet.answers(&[]));
        assert!(!fleet.answers(&[claude("opus")]));
    }

    #[test]
    fn two_members_on_one_model_cannot_answer() {
        assert!(!one_machine().answers(&[claude("opus"), claude("opus")]));
    }

    #[test]
    fn a_member_that_names_no_model_is_on_the_fleets() {
        let fleet = one_machine();
        assert!(!fleet.answers(&[CouncilSeat::default(), claude("opus")]));
        assert!(fleet.answers(&[CouncilSeat::default(), claude("fable")]));
    }

    #[test]
    fn two_members_on_different_models_can_answer() {
        assert!(one_machine().answers(&[claude("opus"), claude("fable")]));
    }

    #[test]
    fn a_third_member_on_a_model_already_there_changes_nothing() {
        assert!(one_machine().answers(&[claude("opus"), claude("opus"), claude("fable")]));
    }

    #[test]
    fn a_codex_member_on_a_chatgpt_plan_can_answer() {
        let mut fleet = Fleet::new();
        let mac = fleet.machine("mac", behind_a_gateway(vec![can(Provider::Codex)]));
        fleet.account(mac, Provider::Codex, "plan@b.dev", AccountStatus::Ready);
        let missing = members_lack(
            &[claude("opus"), codex("gpt-5.5")],
            &fleet.settings,
            &fleet.view(),
        );
        assert_eq!(missing, None);
    }

    #[test]
    fn members_on_different_models_cannot_answer_while_they_are_not_ready() {
        assert!(!one_machine().answers(&[claude("opus"), codex("gpt-5.5")]));
    }
}

mod readiness {
    use super::*;

    #[test]
    fn a_machine_that_is_not_listed_or_not_read_does_not_count() {
        let mut fleet = Fleet::new();
        fleet.unlisted(behind_a_gateway(Vec::new()));
        assert_eq!(fleet.ready(&[claude("opus")]), []);
        let unread = Machine {
            id: MachineId::random(),
            name: "new".into(),
            address: "http://new:4400".into(),
            key: Default::default(),
        };
        fleet.settings.machines.push(unread);
        assert_eq!(fleet.ready(&[claude("opus")]), []);
    }

    #[test]
    fn no_machine_that_runs_every_agent_is_not_ready() {
        let mut fleet = Fleet::new();
        let mac = fleet.machine("mac", behind_a_gateway(vec![can(Provider::Codex)]));
        let vps = fleet.machine("vps", behind_a_gateway(vec![can(Provider::Grok)]));
        for owner in [mac, vps] {
            fleet.of_kind(
                owner,
                Provider::Codex,
                AccountKind::ApiKey,
                "key",
                AccountStatus::Ready,
            );
            fleet.account(owner, Provider::Grok, "grok", AccountStatus::Ready);
        }
        assert_eq!(fleet.ready(&[codex("gpt-5.5")]), [mac]);
        assert_eq!(fleet.ready(&[on(Provider::Grok, "grok-5")]), [vps]);
        assert_eq!(
            fleet.ready(&[codex("gpt-5.5"), on(Provider::Grok, "grok-5")]),
            []
        );
    }

    #[test]
    fn a_machine_whose_agent_cannot_take_a_seat_does_not_run_it() {
        let mut fleet = Fleet::new();
        let mac = fleet.machine(
            "mac",
            behind_a_gateway(vec![cannot(Provider::Codex, "Codex 0.1.0 is too old.")]),
        );
        fleet.of_kind(
            mac,
            Provider::Codex,
            AccountKind::ApiKey,
            "key",
            AccountStatus::Ready,
        );
        assert_eq!(fleet.ready(&[codex("gpt-5.5")]), []);
    }

    #[test]
    fn a_machine_whose_claude_code_is_too_old_does_not_run_claude() {
        let mut fleet = Fleet::new();
        let old = MachineHeld {
            claude: Some(ClaudeCode {
                version: Some("1.0.0".into()),
            }),
            ..behind_a_gateway(vec![can(Provider::Codex)])
        };
        let mac = fleet.machine("mac", old);
        fleet.of_kind(
            mac,
            Provider::Codex,
            AccountKind::ApiKey,
            "key",
            AccountStatus::Ready,
        );
        assert_eq!(fleet.ready(&[claude("opus")]), []);
        assert_eq!(fleet.ready(&[codex("gpt-5.5")]), [mac]);
    }

    #[test]
    fn a_machine_with_no_sandbox_runs_no_agent() {
        let mut fleet = Fleet::new();
        let held = MachineHeld {
            sandbox: Some(false),
            ..behind_a_gateway(Vec::new())
        };
        fleet.machine("mac", held);
        assert_eq!(fleet.ready(&[claude("opus")]), []);
    }

    #[test]
    fn a_claude_entry_with_no_account_needs_an_account_or_a_gateway() {
        let mut fleet = Fleet::new();
        let mac = fleet.machine("mac", runs(Vec::new()));
        assert_eq!(fleet.ready(&[claude("opus")]), []);
        fleet.account(mac, Provider::Codex, "codex@a.dev", AccountStatus::Ready);
        assert_eq!(fleet.ready(&[claude("opus")]), []);
        fleet.account(mac, Provider::Claude, "one@a.dev", AccountStatus::Ready);
        assert_eq!(fleet.ready(&[claude("opus")]), [mac]);
    }

    #[test]
    fn a_gateway_counts_with_its_address_and_either_key() {
        for (keys, counts) in [
            (gateway(GatewayUrlSource::Stored, true, false), true),
            (gateway(GatewayUrlSource::Install, false, true), true),
            (gateway(GatewayUrlSource::Stored, false, false), false),
            (gateway(GatewayUrlSource::None, true, true), false),
            (None, false),
        ] {
            let mut fleet = Fleet::new();
            fleet.machine(
                "mac",
                MachineHeld {
                    gateway: keys,
                    ..runs(Vec::new())
                },
            );
            assert_eq!(
                fleet.ready(&[claude("opus")]).len() == 1,
                counts,
                "{keys:?}"
            );
        }
    }

    #[test]
    fn a_gateway_that_issues_keys_counts_with_no_stored_key() {
        for (url, mode, counts) in [
            (GatewayUrlSource::Install, KeysMode::Issued, true),
            (GatewayUrlSource::Stored, KeysMode::IssuedOrStatic, true),
            (GatewayUrlSource::Stored, KeysMode::Static, false),
            (GatewayUrlSource::None, KeysMode::Issued, false),
        ] {
            let mut fleet = Fleet::new();
            fleet.machine(
                "mac",
                MachineHeld {
                    gateway: gateway(url, false, false),
                    session_keys: Some(SessionKeys {
                        mode,
                        epoch: None,
                        refused: None,
                    }),
                    ..runs(Vec::new())
                },
            );
            assert_eq!(
                fleet.ready(&[claude("opus")]).len() == 1,
                counts,
                "{url:?} {mode:?}"
            );
        }
    }

    #[test]
    fn a_default_login_that_names_no_account_counts_where_a_start_would_take_it() {
        let mut fleet = Fleet::new();
        let mac = fleet.machine(
            "mac",
            MachineHeld {
                claude_unnamed: true,
                ..runs(Vec::new())
            },
        );
        assert_eq!(fleet.ready(&[claude("opus")]), [mac]);
        fleet.of_kind(
            mac,
            Provider::Claude,
            AccountKind::ApiKey,
            "key",
            AccountStatus::AtLimit,
        );
        assert_eq!(fleet.ready(&[claude("opus")]), [mac]);
        assert_eq!(
            at_limit_on(
                &wanted(&[claude("opus")]),
                &fleet.settings,
                &fleet.view(),
                mac
            ),
            Vec::<String>::new()
        );
        fleet.account(mac, Provider::Claude, "one@a.dev", AccountStatus::SignedOut);
        assert_eq!(fleet.ready(&[claude("opus")]), []);
    }

    #[test]
    fn a_gateway_serves_claude_alone() {
        let mut fleet = Fleet::new();
        fleet.machine(
            "mac",
            behind_a_gateway(vec![can(Provider::Codex), can(Provider::Grok)]),
        );
        assert_eq!(fleet.ready(&[codex("gpt-5.5")]), []);
        assert_eq!(fleet.ready(&[on(Provider::Grok, "grok-5")]), []);
    }

    #[test]
    fn a_codex_entry_with_no_account_runs_on_a_plan() {
        let mut fleet = Fleet::new();
        let mac = fleet.machine("mac", runs(vec![can(Provider::Codex)]));
        fleet.account(mac, Provider::Codex, "plan@a.dev", AccountStatus::Ready);
        assert_eq!(fleet.ready(&[codex("gpt-5.5")]), [mac]);
        fleet.of_kind(
            mac,
            Provider::Codex,
            AccountKind::ApiKey,
            "key",
            AccountStatus::Ready,
        );
        assert_eq!(fleet.ready(&[codex("gpt-5.5")]), [mac]);
    }

    #[test]
    fn an_antigravity_entry_is_ready_where_its_seat_can_run() {
        let mut fleet = Fleet::new();
        let mac = fleet.machine("mac", runs(vec![can(Provider::Antigravity)]));
        let list = [on(Provider::Antigravity, "gemini-3.5-pro")];
        assert_eq!(fleet.ready(&list), [mac]);
        fleet.machines[0].1 = runs(vec![cannot(Provider::Antigravity, "Not signed in.")]);
        assert_eq!(fleet.ready(&list), []);
    }

    #[test]
    fn an_account_counts_while_it_is_signed_in_and_at_limit_still_counts() {
        for (status, counts) in [
            (AccountStatus::Ready, true),
            (AccountStatus::AtLimit, true),
            (AccountStatus::SignedOut, false),
            (AccountStatus::Failed, false),
            (AccountStatus::Unknown, false),
        ] {
            let mut fleet = Fleet::new();
            let mac = fleet.machine("mac", runs(Vec::new()));
            fleet.account(mac, Provider::Claude, "one@a.dev", status);
            let list = [claude("opus")];
            assert_eq!(fleet.ready(&list).len() == 1, counts, "{status:?}");
        }
    }

    #[test]
    fn an_account_of_another_provider_or_one_taken_away_does_not_count() {
        let mut fleet = Fleet::new();
        let mac = fleet.machine("mac", runs(Vec::new()));
        let one = fleet.account(mac, Provider::Codex, "one@a.dev", AccountStatus::Ready);
        let list = [claude("opus")];
        assert_eq!(fleet.ready(&list), []);
        fleet.account(mac, Provider::Claude, "one@a.dev", AccountStatus::Ready);
        assert_eq!(fleet.ready(&list), [mac]);
        let mut disabled = fleet.settings.clone();
        disabled
            .accounts
            .providers
            .entry(Provider::Claude)
            .or_default()
            .disabled
            .insert(one.clone());
        let shown = std::mem::replace(&mut fleet.settings, disabled);
        assert_eq!(fleet.ready(&list), []);
        fleet.settings = shown;
        fleet.accounts[1].removed = true;
        assert_eq!(fleet.ready(&list), []);
    }

    #[test]
    fn a_grok_account_at_limit_still_counts_where_its_seat_waits_on_the_account_alone() {
        for (status, account_only, counts) in [
            (AccountStatus::AtLimit, true, true),
            (AccountStatus::AtLimit, false, false),
            (AccountStatus::SignedOut, true, false),
        ] {
            let mut fleet = Fleet::new();
            let mut grok = cannot(Provider::Grok, "label is at its limit on mac.");
            grok.seat.account_only = account_only;
            let mac = fleet.machine("mac", runs(vec![grok]));
            fleet.account(mac, Provider::Grok, "label", status);
            let list = [on(Provider::Grok, "grok-5")];
            assert_eq!(fleet.ready(&list).len() == 1, counts, "{status:?}");
        }
    }

    #[test]
    fn an_entry_with_no_account_is_judged_on_the_account_a_start_would_choose() {
        let agents = || vec![can(Provider::Codex), can(Provider::Grok)];
        for (provider, kind, entry, counts) in [
            (
                Provider::Claude,
                AccountKind::Subscription,
                claude("opus"),
                false,
            ),
            (
                Provider::Codex,
                AccountKind::ApiKey,
                codex("gpt-5.5"),
                false,
            ),
            (
                Provider::Grok,
                AccountKind::Subscription,
                on(Provider::Grok, "grok-5"),
                true,
            ),
        ] {
            let mut fleet = Fleet::new();
            let mac = fleet.machine("mac", runs(agents()));
            fleet.of_kind(mac, provider, kind, "a", AccountStatus::SignedOut);
            fleet.of_kind(mac, provider, kind, "b", AccountStatus::Ready);
            assert_eq!(fleet.ready(&[entry]).len() == 1, counts, "{provider:?}");
        }
    }

    #[test]
    fn a_machine_that_is_busy_paused_or_offline_still_counts() {
        let mut fleet = Fleet::new();
        let busy = fleet.machine("busy", behind_a_gateway(Vec::new()));
        let paused = fleet.machine("paused", behind_a_gateway(Vec::new()));
        let offline = fleet.machine("offline", behind_a_gateway(Vec::new()));
        fleet.settings.paused.insert(paused);
        fleet.machines[2].2 = false;
        let mut view = StoreView::builder();
        for (id, held, online) in &fleet.machines {
            view = view.held(*id, held.clone()).sample(Record {
                owner: *id,
                version: 3,
                deleted: false,
                body: MachineSample {
                    load_per_core: 40.0,
                    sessions: 99,
                    ..MachineSample::fixture()
                },
            });
            if *online {
                view = view.online(*id);
            }
        }
        assert_eq!(
            lacking_nothing(&[claude("opus")], &fleet.settings, &view.build()),
            [busy, paused, offline]
        );
    }
}

mod advising {
    use super::*;
    use crate::factory::council::ready::cannot_advise;

    #[test]
    fn it_names_the_council_first_then_the_seats_and_nothing_once_both_are_ready() {
        let mut fleet = Fleet::new();
        let machine = fleet.machine("studio", behind_a_gateway(vec![can(Provider::Grok)]));
        let mut council = foundry_proto::settings::CouncilSettings::default();
        let missing =
            |fleet: &Fleet, council: &_| cannot_advise(council, &fleet.settings, &fleet.view());
        assert_eq!(
            missing(&fleet, &council).as_deref(),
            Some(
                "The council cannot answer questions: it needs at least two members on different models."
            )
        );
        council.members = vec![claude("opus"), claude("sonnet")];
        assert_eq!(missing(&fleet, &council), None);
        fleet.account(
            machine,
            Provider::Grok,
            "two@x.com",
            AccountStatus::SignedOut,
        );
        council = council.with(
            foundry_proto::settings::CouncilLens::Intent,
            on(Provider::Grok, "grok-4.5"),
        );
        assert_eq!(
            missing(&fleet, &council).as_deref(),
            Some("No machine can run the council's seats: no Grok account is signed in.")
        );
        fleet.accounts[0].status = AccountStatus::AtLimit;
        assert_eq!(missing(&fleet, &council), None);
    }
}

mod a_plan_needs_a_worker_that_takes_it {
    use foundry_proto::messages::CODEX_PLANS_SINCE;

    use super::*;

    const OLD: u16 = CODEX_PLANS_SINCE - 1;

    fn missing_on_an_older_machine(kind: AccountKind, status: AccountStatus) -> Vec<String> {
        let mut fleet = Fleet::new();
        let mac = fleet.machine("mac", runs(vec![can(Provider::Codex)]));
        fleet.of_kind(mac, Provider::Codex, kind, "ours", status);
        let view = fleet.view();
        let wanted = wanted(&[codex("gpt-5.5")]);
        assert!(missing_on(&wanted, &fleet.settings, &view, mac).is_empty());
        missing_on(&wanted, &fleet.settings, &view.speaking(mac, OLD), mac)
    }

    #[test]
    fn a_seat_on_a_plan_is_missing_from_an_older_machine() {
        for status in [AccountStatus::Ready, AccountStatus::AtLimit] {
            assert_eq!(
                missing_on_an_older_machine(AccountKind::Subscription, status),
                [format!("speaks protocol {OLD}, below CODEX_PLANS_SINCE")],
                "{status:?}"
            );
        }
    }

    #[test]
    fn a_seat_on_a_key_or_an_endpoint_still_runs_there() {
        for kind in [AccountKind::ApiKey, AccountKind::Endpoint] {
            assert_eq!(
                missing_on_an_older_machine(kind, AccountStatus::Ready),
                Vec::<String>::new(),
                "{kind:?}"
            );
        }
    }
}

mod the_machine_picks_the_account {
    use serde_json::json;

    use super::*;

    fn stored(provider: &str, model: &str, account: &str) -> CouncilSeat {
        serde_json::from_value(json!({
            "agent": { "provider": provider, "model": model, "effort": "high" },
            "account": account
        }))
        .unwrap()
    }

    #[test]
    fn a_member_stored_with_an_account_of_one_machine_is_ready_on_another() {
        let mut fleet = Fleet::new();
        let a = fleet.machine("a", runs(vec![can(Provider::Grok)]));
        let b = fleet.machine("b", behind_a_gateway(vec![can(Provider::Grok)]));
        fleet.account(a, Provider::Grok, "one@a.dev", AccountStatus::Ready);
        fleet.account(b, Provider::Grok, "two@b.dev", AccountStatus::Ready);
        let list = [claude("opus"), stored("grok", "grok-4.5", "org/one@a.dev")];
        assert_eq!(fleet.ready(&list), [b]);
        assert!(fleet.answers(&list));
    }

    #[test]
    fn a_stored_account_at_its_limit_is_not_waited_for_while_another_is_ready() {
        let mut fleet = Fleet::new();
        let mac = fleet.machine("mac", runs(vec![can(Provider::Grok)]));
        let full = fleet.account(mac, Provider::Grok, "full", AccountStatus::AtLimit);
        fleet.account(mac, Provider::Grok, "free", AccountStatus::Ready);
        let list = [stored("grok", "grok-4.5", &full.to_string())];
        let waits = at_limit_on(&wanted(&list), &fleet.settings, &fleet.view(), mac);
        assert!(waits.is_empty(), "{waits:?}");
    }
}
