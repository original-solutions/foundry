use foundry_proto::factory::{AccountKind, AccountStatus, AgentCan, AgentHeld, ClaudeCode};

use super::codex_seats::{able, account, key, named, ordered, view};
use super::*;

fn codex(build: AgentCan) -> AgentHeld {
    AgentHeld {
        provider: Provider::Codex,
        version: Some("0.180.0".into()),
        models: Vec::new(),
        seat: AgentCan::default(),
        build,
        signed_in: None,
        accounts: false,
    }
}

fn without_claude(build: Option<AgentCan>) -> MachineHeld {
    MachineHeld {
        claude: Some(ClaudeCode { version: None }),
        agents: build.map(codex).into_iter().collect(),
        ..holds(&[LOGIN], true)
    }
}

fn placed(
    view: &StoreView,
    settings: &SharedSettings,
    provider: Provider,
    need: Need,
) -> Result<MachineId, Vec<String>> {
    let who = For::project(LOGIN, settings, ProjectId::random()).run_on(settings, provider);
    let taken = could_take(view, &BTreeSet::new(), who.clone(), need);
    let placed = place_check(view, settings, who, need, &|_| 0, &ForGates::default());
    assert_eq!(
        placed.as_ref().ok().into_iter().collect::<Vec<_>>(),
        taken.iter().take(1).collect::<Vec<_>>(),
        "the gate queue asks the question a placement does"
    );
    placed.map_err(|refused| refused.reasons)
}

#[test]
fn a_build_goes_where_the_first_codex_key_is_ready_and_never_to_the_next_key() {
    let (b, c) = (MachineId::random(), MachineId::random());
    let settings = named(
        ordered(SharedSettings::default(), &["first", "next"]),
        &[(b, "b"), (c, "c")],
    );
    let view = view(
        &[
            (b, without_claude(Some(able()))),
            (c, without_claude(Some(able()))),
        ],
        [
            key(b, "first", AccountStatus::Failed),
            key(b, "next", AccountStatus::Ready),
            key(c, "first", AccountStatus::Ready),
        ],
    );
    assert_eq!(placed(&view, &settings, Provider::Codex, Need::Run), Ok(c));
}

#[test]
fn a_build_waits_with_each_machines_reason_when_no_key_is_ready() {
    let (b, c) = (MachineId::random(), MachineId::random());
    let mut settings = named(
        ordered(SharedSettings::default(), &["first"]),
        &[(b, "b"), (c, "c")],
    );
    settings
        .accounts
        .providers
        .get_mut(&Provider::Codex)
        .unwrap()
        .disabled
        .insert(key(c, "only c", AccountStatus::Ready).identity);
    let view = view(
        &[
            (b, without_claude(Some(able()))),
            (c, without_claude(Some(able()))),
        ],
        [
            key(b, "first", AccountStatus::Failed),
            key(c, "only c", AccountStatus::Ready),
        ],
    );
    let mut reasons = placed(&view, &settings, Provider::Codex, Need::Run).unwrap_err();
    reasons.sort();
    assert_eq!(reasons, ["b: first is Failed", "c: no Codex account"]);
}

#[test]
fn a_chatgpt_plan_pays_for_a_build_by_its_place_in_the_order() {
    let mac = MachineId::random();
    let settings = named(
        ordered(SharedSettings::default(), &["plan", "ours"]),
        &[(mac, "mac")],
    );
    let machines = [(mac, without_claude(Some(able())))];
    let build = |accounts: Vec<AccountRecord>, settings: &SharedSettings| {
        placed(
            &view(&machines, accounts),
            settings,
            Provider::Codex,
            Need::Run,
        )
    };
    let plan = |status| account(mac, AccountKind::Subscription, "plan", status);
    let (ready, failed) = (AccountStatus::Ready, AccountStatus::Failed);
    assert_eq!(build(vec![plan(ready)], &settings), Ok(mac));
    for kind in [AccountKind::ApiKey, AccountKind::Endpoint] {
        let ours = |status| account(mac, kind, "ours", status);
        assert_eq!(build(vec![plan(ready), ours(failed)], &settings), Ok(mac));
        assert_eq!(
            build(vec![plan(failed), ours(ready)], &settings),
            Err(vec!["mac: plan is Failed".to_owned()])
        );
    }
}

#[test]
fn a_plan_that_is_disabled_or_on_another_machine_is_passed_over() {
    let (mac, other) = (MachineId::random(), MachineId::random());
    let mut settings = named(
        ordered(SharedSettings::default(), &["plan", "ours"]),
        &[(mac, "mac")],
    );
    let machines = [(mac, without_claude(Some(able())))];
    let build = |accounts: Vec<AccountRecord>, settings: &SharedSettings| {
        placed(
            &view(&machines, accounts),
            settings,
            Provider::Codex,
            Need::Run,
        )
    };
    let plan = |owner| {
        account(
            owner,
            AccountKind::Subscription,
            "plan",
            AccountStatus::Failed,
        )
    };
    let none = Err(vec!["mac: no Codex account".to_owned()]);
    let ours = key(mac, "ours", AccountStatus::Ready);
    assert_eq!(build(vec![plan(other), ours.clone()], &settings), Ok(mac));
    assert_eq!(build(vec![plan(other)], &settings), none);

    settings
        .accounts
        .providers
        .get_mut(&Provider::Codex)
        .unwrap()
        .disabled
        .insert(plan(mac).identity);
    assert_eq!(build(vec![plan(mac), ours], &settings), Ok(mac));
    assert_eq!(build(vec![plan(mac)], &settings), none);
}

#[test]
fn a_machine_without_claude_code_takes_a_codex_build_and_its_gate_and_nothing_on_claude() {
    let mac = MachineId::random();
    let settings = named(SharedSettings::default(), &[(mac, "mac")]);
    let held = MachineHeld {
        review: true,
        ..without_claude(Some(able()))
    };
    let view = view(&[(mac, held)], [key(mac, "ours", AccountStatus::Ready)]);
    let unknown = || Err(vec!["mac: Claude Code version unknown".to_owned()]);
    for need in [Need::Run, Need::Gate] {
        assert_eq!(placed(&view, &settings, Provider::Codex, need), Ok(mac));
        assert_eq!(placed(&view, &settings, Provider::Claude, need), unknown());
    }
    for need in [Need::GateSession, Need::Council] {
        assert_eq!(
            placed(&view, &settings, Provider::Codex, need),
            unknown(),
            "{need:?} runs Claude whatever the build runs"
        );
    }
}

#[test]
fn a_codex_builds_gate_needs_no_codex_and_no_key() {
    let mac = MachineId::random();
    let settings = named(SharedSettings::default(), &[(mac, "mac")]);
    let view = view(&[(mac, without_claude(None))], []);
    assert_eq!(
        placed(&view, &settings, Provider::Codex, Need::Gate),
        Ok(mac)
    );
}

#[test]
fn a_machine_that_does_not_report_it_can_run_a_build_is_passed_over_with_a_reason() {
    for (build, why) in [
        (None, "Codex is not installed on mac."),
        (
            Some(AgentCan::default()),
            "mac has not reported that it can run a Codex build.",
        ),
        (
            Some(AgentCan {
                can: false,
                why: Some("bwrap is not installed".into()),
                account_only: false,
            }),
            "bwrap is not installed",
        ),
    ] {
        let mac = MachineId::random();
        let settings = named(SharedSettings::default(), &[(mac, "mac")]);
        let mut held = without_claude(build);
        for agent in &mut held.agents {
            agent.seat = able();
        }
        let view = view(&[(mac, held)], [key(mac, "ours", AccountStatus::Ready)]);
        assert_eq!(
            placed(&view, &settings, Provider::Codex, Need::Run),
            Err(vec![format!("mac: {why}")])
        );
    }
}

mod a_plan_needs_a_worker_that_takes_it {
    use foundry_proto::messages::CODEX_PLANS_SINCE;

    use super::*;

    const OLD: u16 = CODEX_PLANS_SINCE - 1;

    fn plan(mac: MachineId) -> AccountRecord {
        account(mac, AccountKind::Subscription, "plan", AccountStatus::Ready)
    }

    fn below() -> String {
        format!("mac: speaks protocol {OLD}, below CODEX_PLANS_SINCE")
    }

    fn built(view: &StoreView, settings: &SharedSettings) -> Result<MachineId, Vec<String>> {
        placed(view, settings, Provider::Codex, Need::Run)
    }

    #[test]
    fn an_older_machine_is_passed_over_with_a_reason() {
        let mac = MachineId::random();
        let settings = named(SharedSettings::default(), &[(mac, "mac")]);
        let view = view(&[(mac, without_claude(Some(able())))], [plan(mac)]);

        assert_eq!(built(&view, &settings), Ok(mac));
        assert_eq!(
            built(&view.speaking(mac, OLD), &settings),
            Err(vec![below()])
        );
    }

    #[test]
    fn a_machine_that_takes_a_plan_gets_the_build_an_older_one_cannot() {
        let (mac, other) = (MachineId::random(), MachineId::random());
        let settings = named(SharedSettings::default(), &[(mac, "mac"), (other, "other")]);
        let machines = [mac, other].map(|machine| (machine, without_claude(Some(able()))));
        let view = view(&machines, [plan(mac), plan(other)]).speaking(mac, OLD);

        assert_eq!(built(&view, &settings), Ok(other));
    }

    #[test]
    fn an_older_machine_still_builds_on_the_key_it_would_choose() {
        for (order, expected) in [
            (["ours", "plan"], None),
            (["plan", "ours"], Some(vec![below()])),
        ] {
            let mac = MachineId::random();
            let settings = named(ordered(SharedSettings::default(), &order), &[(mac, "mac")]);
            let accounts = [plan(mac), key(mac, "ours", AccountStatus::Ready)];
            let view = view(&[(mac, without_claude(Some(able())))], accounts).speaking(mac, OLD);

            assert_eq!(
                built(&view, &settings),
                expected.map_or(Ok(mac), Err),
                "{order:?}"
            );
        }
    }
}
