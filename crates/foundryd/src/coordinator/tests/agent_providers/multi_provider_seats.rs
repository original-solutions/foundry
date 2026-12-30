use foundry_proto::messages::{
    CODEX_SEATS_OPEN_SINCE, CODEX_SEATS_SINCE, MULTI_PROVIDER_SEATS_SINCE,
};
use foundry_proto::settings::{CouncilSeat, CouncilSettings, SeatAgent};

use super::*;

const BELOW_AGENTS: u16 = MULTI_PROVIDER_SEATS_SINCE - 1;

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
    Edit::SetCouncil { settings }
}

fn one(seat: CouncilSeat) -> CouncilSettings {
    CouncilSettings {
        intent: seat,
        ..CouncilSettings::default()
    }
}

fn taken_at(council: &CouncilSettings) -> u16 {
    if council.intent.codex.is_some() {
        CODEX_SEATS_OPEN_SINCE
    } else {
        MULTI_PROVIDER_SEATS_SINCE
    }
}

fn taken_from(edit: &Edit) -> u16 {
    match edit {
        Edit::SetCouncil { settings } => taken_at(settings),
        other => panic!("{other:?} saves no council"),
    }
}

fn stored(council: CouncilSettings) -> SharedSettings {
    SharedSettings { council, ..base() }
}

fn setting() -> Vec<(Edit, &'static str)> {
    vec![
        (set(one(grok())), "Grok"),
        (set(one(antigravity())), "Antigravity"),
        (
            set(CouncilSettings {
                correctness: grok(),
                ..CouncilSettings::default()
            }),
            "Grok",
        ),
        (
            set(CouncilSettings {
                shipping_risk: antigravity(),
                ..one(codex())
            }),
            "Antigravity",
        ),
    ]
}

fn changing() -> Vec<Edit> {
    vec![
        set(one(on(Provider::Grok, "grok-4.6", Some("high")))),
        set(one(on(Provider::Grok, "grok-4.5", Some("low")))),
        set(CouncilSettings {
            correctness: grok(),
            ..one(grok())
        }),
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
    for (edit, agent) in setting() {
        for (other, sentence) in [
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
        let (_dir, coordinator) = acting_here(stored(one(grok())), Some(BELOW_AGENTS));
        let answer = said(made(&coordinator, None, edit.clone()).await);
        assert_eq!(answer, older("Grok"), "{edit:?}");
    }
}

#[tokio::test]
async fn clearing_a_seats_agent_and_saving_what_is_stored_are_taken_in_every_fleet() {
    for held in [one(grok()), one(antigravity())] {
        let kept = set(CouncilSettings {
            correctness: claude(),
            ..held.clone()
        });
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
    let kept = set(CouncilSettings {
        correctness: claude(),
        ..one(grok())
    });
    let edits = setting()
        .into_iter()
        .chain(changing().into_iter().map(|edit| (edit, "Grok")))
        .chain([(kept, "Grok")]);
    for (edit, agent) in edits {
        let held = Held::of(&settings, &edit);
        for speaks in [BELOW, CODEX_SEATS_SINCE, BELOW_AGENTS] {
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
        lock(&coordinator.speaks).insert(id(B), taken_from(&edit));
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
    for council in [
        one(grok()),
        one(antigravity()),
        CouncilSettings {
            correctness: antigravity(),
            ..CouncilSettings::default()
        },
        CouncilSettings {
            shipping_risk: grok(),
            ..one(codex())
        },
    ] {
        for protocol in [Some(BELOW_AGENTS), Some(CODEX_SEATS_SINCE), None] {
            let (_dir, coordinator) = acting_here(stored(council.clone()), Some(BELOW));
            assert!(!lists(&coordinator, protocol).await, "{council:?}");
        }
        let needs = taken_at(&council);
        let (_dir, coordinator) = acting_here(stored(council), Some(BELOW));
        assert!(lists(&coordinator, Some(needs)).await);
    }
    let (_dir, coordinator) = acting_here(stored(one(claude())), Some(BELOW));
    assert!(lists(&coordinator, Some(BELOW)).await);
}
