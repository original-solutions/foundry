use foundry_proto::factory::FactorySettings;
use foundry_proto::messages::CODEX_BUILDS_OPEN_SINCE;

use super::*;

const BELOW_BUILDS: u16 = CODEX_BUILDS_OPEN_SINCE - 1;

fn on(model: &str, effort: &str) -> FactorySettings {
    FactorySettings {
        codex: Some(AgentModel {
            model: model.into(),
            effort: effort.into(),
        }),
        ..FactorySettings::default()
    }
}

fn set(settings: FactorySettings) -> Edit {
    Edit::SetFactory { settings }
}

fn stored(factory: Option<FactorySettings>) -> SharedSettings {
    SharedSettings { factory, ..base() }
}

fn setting() -> Vec<Edit> {
    vec![set(on("gpt-5.4", "high")), set(on("gpt-5.5", "low"))]
}

fn kept() -> Edit {
    set(FactorySettings {
        paused: true,
        ..on("gpt-5.5", "high")
    })
}

fn clearing() -> Vec<Edit> {
    vec![
        set(FactorySettings::default()),
        Edit::Dismiss {
            setting: SettingKey::Factory,
        },
    ]
}

#[tokio::test]
async fn builds_are_not_set_to_codex_while_a_machine_cannot_run_a_codex_build() {
    for (other, sentence) in [
        (Some(BELOW_BUILDS), OLDER),
        (Some(BELOW), OLDER),
        (None, NOT_KNOWN),
    ] {
        for held in [None, Some(on("gpt-5.5", "high"))] {
            let (_dir, coordinator) = acting_here(stored(held), other);
            let before = coordinator.held().await.unwrap();
            for edit in setting() {
                for from in [None, Some(id(B))] {
                    let answer = said(made(&coordinator, from, edit.clone()).await);
                    assert_eq!(answer, sentence, "{edit:?}");
                }
            }
            assert_eq!(coordinator.held().await.unwrap(), before);
        }
    }
    for edit in setting() {
        let (_dir, coordinator) = acting_here(stored(None), Some(CODEX_BUILDS_OPEN_SINCE));
        made(&coordinator, None, edit.clone()).await.unwrap();
        let now = coordinator.held().await.unwrap();
        assert_eq!(now.factory.map(set), Some(edit));
    }
}

#[tokio::test]
async fn builds_are_set_to_codex_while_a_machine_last_seen_at_the_constant_is_offline() {
    for edit in setting() {
        let (_dir, coordinator) = acting_here(stored(None), Some(CODEX_BUILDS_OPEN_SINCE));
        assert!(!coordinator.peers.online().contains(&id(B)));
        made(&coordinator, None, edit.clone()).await.unwrap();
        let now = coordinator.held().await.unwrap();
        assert_eq!(now.factory.map(set), Some(edit));
    }
}

#[tokio::test]
async fn a_refused_build_leaves_the_settings_the_accounts_and_a_running_claude_session() {
    for (other, sentence) in [(Some(BELOW_BUILDS), OLDER), (None, NOT_KNOWN)] {
        let settings = SharedSettings {
            factory: Some(on("gpt-5.5", "high")),
            ..fleet()
        };
        let (_dir, coordinator) = acting_here(settings, other);
        refused_with_nothing_changed(&coordinator, setting(), sentence).await;
    }
}

#[tokio::test]
async fn clearing_the_builds_codex_and_saving_what_is_stored_are_taken_in_every_fleet() {
    for other in [Some(BELOW_BUILDS), Some(BELOW), None] {
        for edit in clearing().into_iter().chain([kept()]) {
            let (_dir, coordinator) = acting_here(stored(Some(on("gpt-5.5", "high"))), other);
            made(&coordinator, None, edit).await.unwrap();
        }
    }
}

#[tokio::test]
async fn a_codex_build_is_never_passed_on_to_an_acting_machine_below_the_constant() {
    let settings = stored(Some(on("gpt-5.5", "high")));
    let (_dir, coordinator) = acting_here(settings.clone(), None);
    for edit in setting() {
        let held = Held::of(&settings, &edit);
        for speaks in [BELOW, AGENT_PROVIDERS_SINCE, BELOW_BUILDS] {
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
        lock(&coordinator.speaks).insert(id(B), CODEX_BUILDS_OPEN_SINCE);
        assert_eq!(coordinator.uncarried(id(B), &edit, held), None);
    }
    lock(&coordinator.speaks).insert(id(B), BELOW);
    for edit in clearing() {
        let held = Held::of(&settings, &edit);
        assert_eq!(coordinator.uncarried(id(B), &edit, held), None, "{edit:?}");
    }
}

#[tokio::test]
async fn a_save_that_keeps_the_builds_codex_goes_only_where_it_can_be_read() {
    let settings = stored(Some(on("gpt-5.5", "high")));
    let (_dir, coordinator) = acting_here(settings.clone(), None);
    let edit = kept();
    let held = Held::of(&settings, &edit);
    lock(&coordinator.speaks).insert(id(B), BELOW);
    assert_eq!(coordinator.uncarried(id(B), &edit, held), Some(BELOW));
    let error = coordinator.held_back(&edit, id(B), BELOW, false, held);
    assert_eq!(said(Err(error)), OLDER);
    lock(&coordinator.speaks).insert(id(B), AGENT_PROVIDERS_SINCE);
    assert_eq!(coordinator.uncarried(id(B), &edit, held), None);
}

#[tokio::test]
async fn a_machine_below_is_not_listed_while_builds_have_codex() {
    let held = stored(Some(on("gpt-5.5", "high")));
    for protocol in [Some(BELOW_BUILDS), Some(BELOW), None] {
        let (_dir, coordinator) = acting_here(held.clone(), Some(BELOW));
        assert!(!lists(&coordinator, protocol).await, "{protocol:?}");
    }
    let (_dir, coordinator) = acting_here(held, Some(BELOW));
    assert!(lists(&coordinator, Some(CODEX_BUILDS_OPEN_SINCE)).await);
    let claude = stored(Some(FactorySettings::default()));
    let (_dir, coordinator) = acting_here(claude, Some(BELOW));
    assert!(lists(&coordinator, Some(BELOW)).await);
}
