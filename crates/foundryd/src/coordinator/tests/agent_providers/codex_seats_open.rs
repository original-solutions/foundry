use foundry_proto::factory::FactorySettings;
use foundry_proto::messages::{
    CODEX_BUILDS_OPEN_SINCE, CODEX_SEATS_OPEN_SINCE, CODEX_SEATS_SINCE, MULTI_PROVIDER_SEATS_SINCE,
};
use foundry_proto::settings::{CouncilLens, CouncilSeat, CouncilSettings, SeatAgent};

use super::*;

const SHUT: u16 = CODEX_SEATS_OPEN_SINCE - 1;

fn model(effort: &str) -> AgentModel {
    AgentModel {
        model: "gpt-5.5".into(),
        effort: effort.into(),
    }
}

fn codex(effort: &str) -> CouncilSeat {
    CouncilSeat {
        codex: Some(model(effort)),
        ..CouncilSeat::default()
    }
}

fn antigravity(effort: &str) -> CouncilSeat {
    CouncilSeat {
        agent: Some(SeatAgent {
            provider: Provider::Antigravity,
            model: "gemini-3.6-flash-high".into(),
            effort: Some(effort.into()),
        }),
        ..CouncilSeat::default()
    }
}

fn seats(intent: CouncilSeat, correctness: CouncilSeat) -> CouncilSettings {
    CouncilSettings::default()
        .with(CouncilLens::Intent, intent)
        .with(CouncilLens::Correctness, correctness)
}

fn claude() -> CouncilSeat {
    CouncilSeat::default()
}

fn set(settings: CouncilSettings) -> Edit {
    Edit::SetCouncil {
        settings,
        keeps: foundry_proto::settings::KeptCouncil::default(),
    }
}

fn stored(council: CouncilSettings) -> SharedSettings {
    SharedSettings { council, ..base() }
}

fn setting_codex_beside_an_agent() -> Vec<(CouncilSettings, Edit)> {
    let both = seats(codex("high"), antigravity("high"));
    vec![
        (CouncilSettings::default(), set(both.clone())),
        (seats(claude(), antigravity("high")), set(both.clone())),
        (
            seats(codex("high"), claude()),
            set(seats(codex("low"), antigravity("high"))),
        ),
        (both.clone(), set(seats(codex("low"), antigravity("high")))),
        (both, set(seats(codex("low"), antigravity("low")))),
    ]
}

fn keeping_codex_beside_an_agent() -> Vec<(CouncilSettings, Edit)> {
    let both = seats(codex("high"), antigravity("high"));
    vec![
        (seats(codex("high"), claude()), set(both.clone())),
        (both.clone(), set(seats(codex("high"), antigravity("low")))),
        (
            both.clone(),
            set(both.clone().with(
                CouncilLens::ShippingRisk,
                CouncilSeat {
                    model: Some("sonnet".into()),
                    ..CouncilSeat::default()
                },
            )),
        ),
        (both, set(seats(claude(), antigravity("high")))),
    ]
}

#[tokio::test]
async fn a_seat_is_not_set_to_codex_beside_an_agent_while_a_machine_has_codex_seats_shut() {
    for (council, edit) in setting_codex_beside_an_agent() {
        for other in [MULTI_PROVIDER_SEATS_SINCE, SHUT] {
            let (_dir, coordinator) = acting_here(stored(council.clone()), Some(other));
            let before = coordinator.held().await.unwrap();
            for from in [None, Some(id(B))] {
                let answer = said(made(&coordinator, from, edit.clone()).await);
                assert_eq!(answer, OLDER, "{edit:?}");
            }
            assert_eq!(coordinator.held().await.unwrap(), before);
        }
        let (_dir, coordinator) = acting_here(stored(council), Some(CODEX_SEATS_OPEN_SINCE));
        made(&coordinator, None, edit.clone()).await.unwrap();
        assert_eq!(set(coordinator.held().await.unwrap().council), edit);
    }
}

#[tokio::test]
async fn a_codex_seat_beside_an_agent_is_not_passed_on_to_a_machine_with_codex_seats_shut() {
    for (council, edit) in setting_codex_beside_an_agent() {
        let settings = stored(council);
        let (_dir, coordinator) = acting_here(settings.clone(), None);
        let held = Held::of(&settings, &edit);
        for speaks in [MULTI_PROVIDER_SEATS_SINCE, SHUT] {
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
        assert_eq!(coordinator.uncarried(id(B), &edit, held), None, "{edit:?}");
    }
}

#[tokio::test]
async fn a_save_that_keeps_or_clears_a_codex_seat_beside_an_agent_needs_only_the_agent() {
    for (council, edit) in keeping_codex_beside_an_agent() {
        let settings = stored(council);
        let (_dir, coordinator) = acting_here(settings.clone(), Some(MULTI_PROVIDER_SEATS_SINCE));
        made(&coordinator, None, edit.clone()).await.unwrap();
        assert_eq!(set(coordinator.held().await.unwrap().council), edit);
        let held = Held::of(&settings, &edit);
        assert_eq!(coordinator.uncarried(id(B), &edit, held), None, "{edit:?}");
    }
}

#[tokio::test]
async fn a_machine_is_listed_only_at_the_highest_constant_that_applies() {
    let builds = Some(FactorySettings {
        codex: Some(model("high")),
        ..FactorySettings::default()
    });
    for (council, factory, needs) in [
        (seats(codex("high"), claude()), None, CODEX_SEATS_OPEN_SINCE),
        (
            seats(codex("high"), antigravity("high")),
            None,
            CODEX_SEATS_OPEN_SINCE,
        ),
        (
            seats(codex("high"), claude()),
            builds.clone(),
            CODEX_BUILDS_OPEN_SINCE,
        ),
        (
            seats(codex("high"), antigravity("high")),
            builds.clone(),
            CODEX_BUILDS_OPEN_SINCE,
        ),
        (
            seats(claude(), antigravity("high")),
            builds.clone(),
            CODEX_BUILDS_OPEN_SINCE,
        ),
        (CouncilSettings::default(), builds, CODEX_BUILDS_OPEN_SINCE),
    ] {
        let settings = SharedSettings {
            council,
            factory,
            ..base()
        };
        for protocol in [Some(needs - 1), Some(CODEX_SEATS_SINCE), None] {
            let (_dir, coordinator) = acting_here(settings.clone(), Some(BELOW));
            assert!(!lists(&coordinator, protocol).await, "{protocol:?} {needs}");
        }
        let (_dir, coordinator) = acting_here(settings, Some(BELOW));
        assert!(lists(&coordinator, Some(needs)).await, "{needs}");
    }
}
