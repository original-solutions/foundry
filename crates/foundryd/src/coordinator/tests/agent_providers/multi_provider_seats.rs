use foundry_proto::messages::{
    CODEX_SEATS_OPEN_SINCE, CODEX_SEATS_SINCE, GROK_SEATS_OPEN_SINCE, MULTI_PROVIDER_SEATS_SINCE,
};
use foundry_proto::settings::{CouncilSeat, CouncilSettings, SeatAgent};

use super::*;
use crate::coordinator::edit_rules::agent_name;

const BELOW_AGENTS: u16 = MULTI_PROVIDER_SEATS_SINCE - 1;
const GROK_SHUT: u16 = GROK_SEATS_OPEN_SINCE - 1;

fn needs(agent: &str) -> u16 {
    match agent {
        "Grok" => GROK_SEATS_OPEN_SINCE,
        _ => MULTI_PROVIDER_SEATS_SINCE,
    }
}

fn older(agent: &str) -> String {
    format!(
        "m1 runs an older Foundry, which cannot run {agent}. Update it, or remove it from the \
         fleet, then try again."
    )
}

fn not_known(agent: &str) -> String {
    format!(
        "Foundry cannot tell yet whether m1 can run {agent}. Bring it online, or remove it from \
         the fleet, then try again."
    )
}

fn on(provider: Provider, model: &str, effort: Option<&str>) -> CouncilSeat {
    CouncilSeat {
        agent: Some(SeatAgent {
            provider,
            model: model.into(),
            effort: effort.map(Into::into),
        }),
        ..CouncilSeat::default()
    }
}

fn grok() -> CouncilSeat {
    on(Provider::Grok, "grok-4.5", Some("high"))
}

fn antigravity() -> CouncilSeat {
    on(Provider::Antigravity, "gemini-3.6-flash-high", None)
}

fn codex() -> CouncilSeat {
    CouncilSeat {
        codex: Some(AgentModel {
            model: "gpt-5.5".into(),
            effort: "high".into(),
        }),
        ..CouncilSeat::default()
    }
}

fn claude() -> CouncilSeat {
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

fn taken_at(council: &CouncilSettings) -> u16 {
    council
        .seats()
        .iter()
        .flat_map(|entry| {
            let agent = entry
                .seat
                .agent
                .as_ref()
                .map(|agent| needs(agent_name(agent.provider)));
            let codex = entry.seat.codex.as_ref().map(|_| CODEX_SEATS_OPEN_SINCE);
            [agent, codex]
        })
        .flatten()
        .max()
        .unwrap()
}

fn taken_from(edit: &Edit) -> u16 {
    match edit {
        Edit::SetCouncil { settings, .. } => taken_at(settings),
        other => panic!("{other:?} saves no council"),
    }
}

fn codex_at(edit: &Edit) -> u16 {
    match edit {
        Edit::SetCouncil { settings, .. }
            if settings
                .seats()
                .iter()
                .any(|entry| entry.seat.codex.is_some()) =>
        {
            CODEX_SEATS_OPEN_SINCE
        }
        _ => 0,
    }
}

fn stored(council: CouncilSettings) -> SharedSettings {
    SharedSettings { council, ..base() }
}

fn setting() -> Vec<(Edit, &'static str, u16)> {
    vec![
        (set(one(grok())), "Grok", MULTI_PROVIDER_SEATS_SINCE),
        (
            set(one(antigravity())),
            "Antigravity",
            MULTI_PROVIDER_SEATS_SINCE,
        ),
        (
            set(CouncilSettings::default()
                .with(foundry_proto::settings::CouncilLens::Correctness, grok())),
            "Grok",
            GROK_SEATS_OPEN_SINCE,
        ),
        (
            set(one(codex()).with(
                foundry_proto::settings::CouncilLens::ShippingRisk,
                antigravity(),
            )),
            "Antigravity",
            MULTI_PROVIDER_SEATS_SINCE,
        ),
    ]
}

fn changing() -> Vec<Edit> {
    vec![
        set(one(on(Provider::Grok, "grok-4.6", Some("high")))),
        set(one(on(Provider::Grok, "grok-4.5", Some("low")))),
        set(one(grok()).with(foundry_proto::settings::CouncilLens::Correctness, grok())),
    ]
}

fn clearing() -> Vec<Edit> {
    vec![
        set(CouncilSettings::default()),
        set(one(claude())),
        Edit::Dismiss {
            setting: SettingKey::Council,
        },
    ]
}

#[tokio::test]
async fn a_seat_is_not_set_to_an_agent_while_a_machine_cannot_run_that_seat() {
    for (edit, agent, _) in setting() {
        for (other, sentence) in [
            (Some(needs(agent) - 1), older(agent)),
            (Some(BELOW_AGENTS), older(agent)),
            (Some(CODEX_SEATS_SINCE), older(agent)),
            (Some(BELOW), older(agent)),
            (None, not_known(agent)),
        ] {
            let (_dir, coordinator) = acting_here(stored(one(codex())), other);
            let before = coordinator.held().await.unwrap();
            for from in [None, Some(id(B))] {
                let answer = said(made(&coordinator, from, edit.clone()).await);
                assert_eq!(answer, sentence, "{edit:?}");
            }
            assert_eq!(coordinator.held().await.unwrap(), before);
        }
        let (_dir, coordinator) =
            acting_here(stored(CouncilSettings::default()), Some(taken_from(&edit)));
        made(&coordinator, None, edit.clone()).await.unwrap();
        assert_eq!(set(coordinator.held().await.unwrap().council), edit);
    }
}

#[tokio::test]
async fn a_seats_agent_is_not_changed_while_a_machine_cannot_run_that_seat() {
    for edit in changing() {
        for other in [BELOW_AGENTS, GROK_SHUT] {
            let (_dir, coordinator) = acting_here(stored(one(grok())), Some(other));
            let answer = said(made(&coordinator, None, edit.clone()).await);
            assert_eq!(answer, older("Grok"), "{edit:?}");
        }
    }
}

#[tokio::test]
async fn clearing_a_seats_agent_and_saving_what_is_stored_are_taken_in_every_fleet() {
    for held in [one(grok()), one(antigravity())] {
        let kept = set(held
            .clone()
            .with(foundry_proto::settings::CouncilLens::Correctness, claude()));
        for other in [Some(BELOW_AGENTS), Some(BELOW), None] {
            for edit in clearing().into_iter().chain([kept.clone()]) {
                let (_dir, coordinator) = acting_here(stored(held.clone()), other);
                made(&coordinator, None, edit).await.unwrap();
            }
        }
    }
}

#[tokio::test]
async fn a_save_that_sets_or_keeps_an_agent_goes_only_where_the_seat_can_be_read() {
    let settings = stored(one(grok()));
    let (_dir, coordinator) = acting_here(settings.clone(), None);
    let kept = set(one(grok()).with(foundry_proto::settings::CouncilLens::Correctness, claude()));
    let edits = setting()
        .into_iter()
        .chain([(kept, "Grok", MULTI_PROVIDER_SEATS_SINCE)])
        .chain(
            changing()
                .into_iter()
                .map(|edit| (edit, "Grok", GROK_SEATS_OPEN_SINCE)),
        );
    for (edit, agent, since) in edits {
        let held = Held::of(&settings, &edit);
        for speaks in [BELOW, CODEX_SEATS_SINCE, BELOW_AGENTS, since - 1] {
            lock(&coordinator.speaks).insert(id(B), speaks);
            assert_eq!(
                coordinator.uncarried(id(B), &edit, held),
                Some(speaks),
                "{edit:?}"
            );
            for forwarded in [false, true] {
                let error = coordinator.held_back(&edit, id(B), speaks, forwarded, held);
                assert_eq!(said(Err(error)), older(agent), "{edit:?}");
            }
        }
        lock(&coordinator.speaks).insert(id(B), since.max(codex_at(&edit)));
        assert_eq!(coordinator.uncarried(id(B), &edit, held), None, "{edit:?}");
    }
    lock(&coordinator.speaks).insert(id(B), BELOW);
    for edit in clearing() {
        let held = Held::of(&settings, &edit);
        assert_eq!(coordinator.uncarried(id(B), &edit, held), None, "{edit:?}");
    }
}

#[tokio::test]
async fn a_machine_below_is_not_listed_while_a_seat_has_an_agent() {
    for (council, needs) in [
        (one(grok()), GROK_SEATS_OPEN_SINCE),
        (one(antigravity()), MULTI_PROVIDER_SEATS_SINCE),
        (
            CouncilSettings::default().with(
                foundry_proto::settings::CouncilLens::Correctness,
                antigravity(),
            ),
            MULTI_PROVIDER_SEATS_SINCE,
        ),
        (
            one(codex()).with(foundry_proto::settings::CouncilLens::ShippingRisk, grok()),
            GROK_SEATS_OPEN_SINCE,
        ),
        (
            one(antigravity()).with(foundry_proto::settings::CouncilLens::Correctness, grok()),
            GROK_SEATS_OPEN_SINCE,
        ),
    ] {
        for protocol in [Some(needs - 1), Some(CODEX_SEATS_SINCE), None] {
            let (_dir, coordinator) = acting_here(stored(council.clone()), Some(BELOW));
            assert!(!lists(&coordinator, protocol).await, "{council:?}");
        }
        let (_dir, coordinator) = acting_here(stored(council), Some(BELOW));
        assert!(lists(&coordinator, Some(needs)).await);
    }
    let (_dir, coordinator) = acting_here(stored(one(claude())), Some(BELOW));
    assert!(lists(&coordinator, Some(BELOW)).await);
}

mod council_list {
    use foundry_proto::messages::COUNCIL_LIST_SINCE;
    use foundry_proto::settings::{CouncilLens, LensSeat};

    use super::*;

    const LIST: &str = "a council that is not one seat per lens";
    const BELOW_LIST: u16 = COUNCIL_LIST_SINCE - 1;

    fn seats(of: &[(CouncilLens, CouncilSeat)]) -> CouncilSettings {
        CouncilSettings::of(
            of.iter()
                .map(|(lens, seat)| LensSeat {
                    lens: *lens,
                    seat: seat.clone(),
                })
                .collect(),
        )
    }

    fn two_on_correctness(second: CouncilSeat) -> CouncilSettings {
        seats(&[
            (CouncilLens::Correctness, claude()),
            (CouncilLens::Correctness, second),
            (CouncilLens::ShippingRisk, claude()),
            (CouncilLens::Intent, claude()),
        ])
    }

    fn lists_of_seats() -> Vec<CouncilSettings> {
        vec![
            two_on_correctness(claude()),
            seats(&[(CouncilLens::Intent, claude())]),
            seats(&[
                (CouncilLens::Correctness, claude()),
                (CouncilLens::Correctness, claude()),
                (CouncilLens::Intent, claude()),
            ]),
        ]
    }

    #[tokio::test]
    async fn a_list_is_refused_while_a_machine_is_below_it_and_taken_once_none_is() {
        for council in lists_of_seats() {
            let edit = set(council);
            for (other, sentence) in [
                (Some(BELOW_LIST), older(LIST)),
                (Some(BELOW), older(LIST)),
                (None, not_known(LIST)),
            ] {
                let (_dir, coordinator) = acting_here(stored(CouncilSettings::default()), other);
                let before = coordinator.held().await.unwrap();
                for from in [None, Some(id(B))] {
                    let answer = said(made(&coordinator, from, edit.clone()).await);
                    assert_eq!(answer, sentence, "{edit:?}");
                }
                assert_eq!(coordinator.held().await.unwrap(), before);
            }
            let (_dir, coordinator) =
                acting_here(stored(CouncilSettings::default()), Some(COUNCIL_LIST_SINCE));
            made(&coordinator, None, edit.clone()).await.unwrap();
            assert_eq!(set(coordinator.held().await.unwrap().council), edit);
        }
    }

    #[tokio::test]
    async fn a_seat_whose_lens_this_build_does_not_know_is_refused() {
        let edit = set(seats(&[
            (CouncilLens::Correctness, claude()),
            (CouncilLens::Unknown, claude()),
        ]));
        let (_dir, coordinator) =
            acting_here(stored(CouncilSettings::default()), Some(COUNCIL_LIST_SINCE));
        let before = coordinator.held().await.unwrap();
        for from in [None, Some(id(B))] {
            let answer = said(made(&coordinator, from, edit.clone()).await);
            assert!(
                answer.contains("names a lens this build does not know"),
                "{answer}"
            );
        }
        assert_eq!(coordinator.held().await.unwrap(), before);
    }

    #[tokio::test]
    async fn one_seat_per_lens_is_taken_in_every_fleet_whatever_is_stored() {
        for held in [
            CouncilSettings::default(),
            two_on_correctness(claude()),
            seats(&[(CouncilLens::Intent, claude())]),
        ] {
            for other in [Some(BELOW_LIST), Some(BELOW), None] {
                for edit in clearing() {
                    let (_dir, coordinator) = acting_here(stored(held.clone()), other);
                    made(&coordinator, None, edit).await.unwrap();
                }
            }
        }
    }

    #[tokio::test]
    async fn a_list_is_not_passed_to_a_machine_below_it() {
        for council in lists_of_seats() {
            let edit = set(council.clone());
            let settings = stored(council);
            let (_dir, coordinator) = acting_here(settings.clone(), None);
            let held = Held::of(&settings, &edit);
            lock(&coordinator.speaks).insert(id(B), BELOW_LIST);
            assert_eq!(
                coordinator.uncarried(id(B), &edit, held),
                Some(BELOW_LIST),
                "{edit:?}"
            );
            let error = coordinator.held_back(&edit, id(B), BELOW_LIST, false, held);
            assert_eq!(said(Err(error)), older(LIST), "{edit:?}");
            lock(&coordinator.speaks).insert(id(B), COUNCIL_LIST_SINCE);
            assert_eq!(coordinator.uncarried(id(B), &edit, held), None, "{edit:?}");
        }
    }

    #[tokio::test]
    async fn a_machine_below_is_not_listed_while_the_stored_list_is_not_one_seat_per_lens() {
        for council in lists_of_seats() {
            for protocol in [Some(BELOW_LIST), Some(MULTI_PROVIDER_SEATS_SINCE), None] {
                let (_dir, coordinator) = acting_here(stored(council.clone()), Some(BELOW));
                assert!(!lists(&coordinator, protocol).await, "{council:?}");
            }
            let (_dir, coordinator) = acting_here(stored(council), Some(BELOW));
            assert!(lists(&coordinator, Some(COUNCIL_LIST_SINCE)).await);
        }
    }

    #[tokio::test]
    async fn the_second_seat_of_a_lens_is_held_to_the_rules_of_its_agent() {
        for (seat, agent) in [(grok(), "Grok"), (antigravity(), "Antigravity")] {
            let edit = set(two_on_correctness(seat));
            let (_dir, coordinator) = acting_here(
                stored(two_on_correctness(claude())),
                Some(CODEX_SEATS_SINCE),
            );
            assert_eq!(said(made(&coordinator, None, edit).await), older(agent));
        }
        let edit = set(two_on_correctness(codex()));
        let (_dir, coordinator) = acting_here(stored(two_on_correctness(claude())), Some(BELOW));
        let answer = said(made(&coordinator, None, edit).await);
        assert!(answer.contains("Codex"), "{answer}");
    }
}

#[tokio::test]
async fn a_grok_seat_set_beside_another_agent_still_waits_for_every_machine_to_open_grok_seats() {
    let both =
        set(one(antigravity()).with(foundry_proto::settings::CouncilLens::Correctness, grok()));
    let (_dir, coordinator) = acting_here(stored(CouncilSettings::default()), Some(GROK_SHUT));
    let answer = said(made(&coordinator, None, both.clone()).await);
    assert_eq!(answer, older("Grok"));
    let settings = stored(CouncilSettings::default());
    lock(&coordinator.speaks).insert(id(B), GROK_SHUT);
    assert_eq!(
        coordinator.uncarried(id(B), &both, Held::of(&settings, &both)),
        Some(GROK_SHUT)
    );
}
