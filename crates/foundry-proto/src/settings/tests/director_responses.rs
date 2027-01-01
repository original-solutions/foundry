use super::*;
use crate::factory::ProjectFactory;
use crate::messages::{DIRECTOR_RESPONSES_SINCE, PROTOCOL, REVIEW_PERSONAS_SINCE};
use serde_json::json;

fn every_word() -> DirectorResponses {
    DirectorResponses {
        needs_info: Some(ProjectNeedsInfo::Draft),
        stuck_retry: Some(StuckRetryMode::Send),
        disputed_finding: Some(DisputedFindingMode::Rule),
    }
}

fn holding(responses: DirectorResponses) -> ProjectFactory {
    ProjectFactory {
        director_responses: responses,
        ..ProjectFactory::default()
    }
}

fn read(responses: serde_json::Value) -> DirectorResponses {
    let mut factory = serde_json::to_value(ProjectFactory::default()).unwrap();
    factory["director_responses"] = responses;
    serde_json::from_value::<ProjectFactory>(factory)
        .unwrap()
        .director_responses
}

#[test]
fn a_projects_director_responses_follow_the_review_personas() {
    assert_eq!(DIRECTOR_RESPONSES_SINCE, REVIEW_PERSONAS_SINCE + 1);
    const { assert!(PROTOCOL >= DIRECTOR_RESPONSES_SINCE) };
}

#[test]
fn a_projects_words_cross_the_wire_by_their_names() {
    let factory = holding(every_word());
    let json = serde_json::to_value(&factory).unwrap();
    assert_eq!(
        json["director_responses"],
        json!({ "needs_info": "draft", "stuck_retry": "send", "disputed_finding": "rule" })
    );
    let back: ProjectFactory = serde_json::from_value(json).unwrap();
    assert_eq!(back, factory);
}

#[test]
fn an_absent_word_writes_no_key_and_neither_does_a_project_that_follows_in_all() {
    let one = holding(DirectorResponses {
        stuck_retry: Some(StuckRetryMode::Off),
        ..DirectorResponses::default()
    });
    let json = serde_json::to_value(&one).unwrap();
    assert_eq!(json["director_responses"], json!({ "stuck_retry": "off" }));
    let json = serde_json::to_value(ProjectFactory::default()).unwrap();
    assert!(json.get("director_responses").is_none(), "{json}");
    assert_eq!(
        serde_json::from_value::<ProjectFactory>(json).unwrap(),
        ProjectFactory::default()
    );
}

#[test]
fn two_projects_that_differ_only_in_their_words_are_not_equal() {
    assert_ne!(holding(every_word()), ProjectFactory::default());
}

#[test]
fn a_word_this_build_does_not_know_reads_as_off_and_never_as_absent() {
    for unknown in [json!("send_all"), json!(7), json!({ "mode": "draft" })] {
        let words = read(json!({
            "needs_info": unknown,
            "stuck_retry": unknown,
            "disputed_finding": unknown,
            "a_later_kind": "draft",
        }));
        assert_eq!(
            words,
            DirectorResponses {
                needs_info: Some(ProjectNeedsInfo::Off),
                stuck_retry: Some(StuckRetryMode::Off),
                disputed_finding: Some(DisputedFindingMode::Off),
            },
            "{unknown}"
        );
    }
    assert_eq!(
        read(json!({ "needs_info": null })),
        DirectorResponses::default()
    );
}

#[test]
fn a_projects_send_for_missing_information_reads_as_off_in_this_build() {
    assert_eq!(
        read(json!({ "needs_info": "send" })).needs_info,
        Some(ProjectNeedsInfo::Off)
    );
}

#[test]
fn a_projects_value_in_effect_is_its_own_word_or_the_fleets() {
    let mut settings = settings();
    let (own, other) = (ProjectId::random(), ProjectId::random());
    settings.director = DirectorSettings {
        needs_info: NeedsInfoMode::Draft,
        stuck_retry: StuckRetryMode::Draft,
        disputed_finding: DisputedFindingMode::Rule,
        paused: true,
        ..DirectorSettings::default()
    };
    settings.project_factory.insert(
        own,
        holding(DirectorResponses {
            needs_info: Some(ProjectNeedsInfo::Off),
            disputed_finding: Some(DisputedFindingMode::Off),
            ..DirectorResponses::default()
        }),
    );
    settings
        .project_factory
        .insert(other, ProjectFactory::default());
    let words = |project| {
        let director = settings.director_of(project);
        assert!(director.paused);
        assert_eq!(
            director.answers_per_issue,
            settings.director.answers_per_issue
        );
        (
            director.needs_info,
            director.stuck_retry,
            director.disputed_finding,
        )
    };
    let fleet = (
        NeedsInfoMode::Draft,
        StuckRetryMode::Draft,
        DisputedFindingMode::Rule,
    );
    assert_eq!(
        words(own),
        (
            NeedsInfoMode::Off,
            StuckRetryMode::Draft,
            DisputedFindingMode::Off
        )
    );
    assert_eq!(words(other), fleet);
    assert_eq!(words(ProjectId::random()), fleet);
}

#[test]
fn a_word_equal_to_the_fleets_stays_when_the_fleets_changes() {
    let mut settings = settings();
    let project = ProjectId::random();
    settings.director.stuck_retry = StuckRetryMode::Send;
    settings.project_factory.insert(
        project,
        holding(DirectorResponses {
            stuck_retry: Some(StuckRetryMode::Send),
            ..DirectorResponses::default()
        }),
    );
    settings.director.stuck_retry = StuckRetryMode::Off;
    assert_eq!(
        settings.director_of(project).stuck_retry,
        StuckRetryMode::Send
    );
}

#[test]
fn a_save_takes_the_words_it_names_and_keeps_the_rest() {
    let held = holding(every_word());
    let sent = holding(DirectorResponses {
        needs_info: None,
        stuck_retry: Some(StuckRetryMode::Draft),
        disputed_finding: None,
    });
    let with = |names: &[&str]| {
        let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        held.responses_with(&sent, &names)
    };
    assert_eq!(with(&[]), every_word());
    assert_eq!(
        with(&[ProjectFactory::RESPONSE_NEEDS_INFO]),
        DirectorResponses {
            needs_info: None,
            ..every_word()
        }
    );
    assert_eq!(
        with(&[ProjectFactory::RESPONSE_STUCK_RETRY]),
        DirectorResponses {
            stuck_retry: Some(StuckRetryMode::Draft),
            ..every_word()
        }
    );
    assert_eq!(
        with(&[ProjectFactory::RESPONSE_DISPUTED_FINDING]),
        DirectorResponses {
            disputed_finding: None,
            ..every_word()
        }
    );
}

#[test]
fn a_cleared_word_sets_none_and_each_new_word_sets_one() {
    let stored = every_word();
    let none = DirectorResponses::default();
    let only = |keep: fn(&mut DirectorResponses, DirectorResponses)| {
        let mut one = none;
        keep(&mut one, stored);
        one
    };
    let words = [
        only(|one, from| one.needs_info = from.needs_info),
        only(|one, from| one.stuck_retry = from.stuck_retry),
        only(|one, from| one.disputed_finding = from.disputed_finding),
    ];

    assert!(!holding(stored).sets_response(none));
    assert!(!holding(stored).sets_response(stored));
    for one in words {
        assert!(!holding(one).sets_response(none), "{one:?}");
        assert!(!holding(stored).sets_response(one), "{one:?}");
        assert!(holding(none).sets_response(one), "{one:?}");
    }
}

#[test]
fn the_stamps_cross_the_wire_and_settings_without_them_read_as_none() {
    let mut settings = settings();
    let (project, by) = (settings.projects[0].id, settings.machines[0].id);
    let json = serde_json::to_value(&settings).unwrap();
    assert!(json.get("director_stamps").is_none(), "{json}");
    let back: SharedSettings = serde_json::from_value(json).unwrap();
    assert_eq!(back, settings);
    let at = Stamp { seq: 46, by };
    settings.director_stamps.insert(project, at);
    let json = serde_json::to_value(&settings).unwrap();
    assert_eq!(
        json["director_stamps"],
        json!({ project.to_string(): serde_json::to_value(at).unwrap() })
    );
    let back: SharedSettings = serde_json::from_value(json).unwrap();
    assert_eq!(back, settings);
}
