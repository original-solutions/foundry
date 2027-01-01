use foundry_proto::factory::{AccountStatus, AgentCan, AgentHeld, ClaudeCode};

use super::codex_seats::{able, key, named, view};
use super::*;

const PASSING: &str = "9.0.0";

fn agent(provider: Provider, seat: AgentCan) -> AgentHeld {
    AgentHeld {
        provider,
        version: Some("1.6.4".into()),
        models: Vec::new(),
        seat,
        build: AgentCan::default(),
        signed_in: Some(true),
        accounts: false,
    }
}

fn held(claude: Option<&str>, agents: Vec<AgentHeld>) -> MachineHeld {
    MachineHeld {
        claude: Some(ClaudeCode {
            version: claude.map(str::to_owned),
        }),
        agents,
        ..holds(&[LOGIN], true)
    }
}

fn unable(why: &str) -> AgentCan {
    AgentCan {
        can: false,
        why: Some(why.to_owned()),
        account_only: false,
    }
}

fn placed(
    view: &StoreView,
    settings: &SharedSettings,
    seats: [Provider; 3],
    need: Need,
) -> Result<MachineId, Vec<String>> {
    let who = For::project(LOGIN, settings, ProjectId::random()).seats_on(settings, &seats);
    let taken = could_take(view, &BTreeSet::new(), who.clone(), need);
    let placed = place_check(view, settings, who, need, &|_| 0, &ForGates::default());
    assert_eq!(
        placed.as_ref().ok().into_iter().collect::<Vec<_>>(),
        taken.iter().take(1).collect::<Vec<_>>(),
        "the gate queue asks the question a placement does"
    );
    placed.map_err(|refused| refused.reasons)
}

const ONE: [Provider; 3] = [Provider::Claude, Provider::Antigravity, Provider::Claude];

#[test]
fn a_council_with_an_antigravity_seat_goes_only_to_a_machine_that_reports_it_can_hold_one() {
    let (a, b) = (MachineId::random(), MachineId::random());
    let settings = named(SharedSettings::default(), &[(a, "a"), (b, "b")]);
    let out = unable("Antigravity is not signed in.");
    let machines = |a_seat: AgentCan, b_seat: AgentCan| {
        let held = |seat| held(Some(PASSING), vec![agent(Provider::Antigravity, seat)]);
        view(&[(a, held(a_seat)), (b, held(b_seat))], [])
    };
    for need in [Need::Council, Need::Shadow] {
        let placed = |view| placed(&view, &settings, ONE, need);
        assert_eq!(placed(machines(able(), out.clone())), Ok(a), "{need:?}");
        assert_eq!(placed(machines(out.clone(), able())), Ok(b), "{need:?}");
        let mut refused = placed(machines(out.clone(), out.clone())).unwrap_err();
        refused.sort();
        assert_eq!(
            refused,
            [
                "a: Antigravity is not signed in.",
                "b: Antigravity is not signed in."
            ],
            "{need:?}"
        );
    }
}

#[test]
fn a_machine_that_reports_nothing_of_a_seat_is_passed_over_with_a_reason() {
    let mac = MachineId::random();
    let settings = named(SharedSettings::default(), &[(mac, "mac")]);
    for (agents, why) in [
        (Vec::new(), "mac: Antigravity is not installed on mac."),
        (
            vec![agent(Provider::Codex, able())],
            "mac: Antigravity is not installed on mac.",
        ),
        (
            vec![agent(Provider::Antigravity, AgentCan::default())],
            "mac: mac has not reported that it can run an Antigravity seat.",
        ),
    ] {
        let view = view(&[(mac, held(Some(PASSING), agents))], []);
        assert_eq!(
            placed(&view, &settings, ONE, Need::Council),
            Err(vec![why.to_owned()])
        );
    }
}

#[test]
fn work_with_no_antigravity_seat_does_not_ask_about_antigravity() {
    let mac = MachineId::random();
    let settings = named(SharedSettings::default(), &[(mac, "mac")]);
    let view = view(&[(mac, held(Some(PASSING), Vec::new()))], []);
    let on_claude = [Provider::Claude; 3];
    assert_eq!(placed(&view, &settings, on_claude, Need::Council), Ok(mac));
    for need in [Need::Run, Need::Gate] {
        assert_eq!(placed(&view, &settings, ONE, need), Ok(mac), "{need:?}");
    }
}

#[test]
fn a_shadow_council_wholly_on_antigravity_needs_no_claude_code() {
    let mac = MachineId::random();
    let settings = named(SharedSettings::default(), &[(mac, "mac")]);
    let agents = vec![agent(Provider::Antigravity, able())];
    let view = view(&[(mac, held(None, agents))], []);
    let on_agy = [Provider::Antigravity; 3];
    assert_eq!(placed(&view, &settings, on_agy, Need::Shadow), Ok(mac));
    assert_eq!(
        placed(&view, &settings, ONE, Need::Shadow),
        Err(vec!["mac: Claude Code version unknown".to_owned()])
    );
}

#[test]
fn a_council_on_codex_and_antigravity_needs_a_machine_that_can_hold_both() {
    let mac = MachineId::random();
    let settings = named(SharedSettings::default(), &[(mac, "mac")]);
    let mixed = [Provider::Codex, Provider::Antigravity, Provider::Claude];
    let with = |codex: AgentCan, agy: AgentCan| {
        let agents = vec![
            agent(Provider::Codex, codex),
            agent(Provider::Antigravity, agy),
        ];
        let held = held(Some(PASSING), agents);
        view(&[(mac, held)], [key(mac, "ours", AccountStatus::Ready)])
    };
    let placed = |view| placed(&view, &settings, mixed, Need::Council);
    assert_eq!(placed(with(able(), able())), Ok(mac));
    assert_eq!(
        placed(with(able(), unable("no agy"))),
        Err(vec!["mac: no agy".to_owned()])
    );
    assert_eq!(
        placed(with(unable("no codex"), able())),
        Err(vec!["mac: no codex".to_owned()])
    );
}

#[test]
fn a_review_already_placed_waits_while_its_machine_cannot_hold_its_antigravity_seat() {
    let mac = MachineId::random();
    let settings = named(SharedSettings::default(), &[(mac, "mac")]);
    let who = For::project(LOGIN, &settings, ProjectId::random()).seats_on(&settings, &ONE);
    let with = |seat| {
        let agents = vec![agent(Provider::Antigravity, seat)];
        view(&[(mac, held(Some(PASSING), agents))], [])
    };
    assert_eq!(seats_wait(&with(able()), &who, mac), None);
    assert_eq!(
        seats_wait(&with(unable("signed out")), &who, mac),
        Some("signed out".to_owned())
    );
}
