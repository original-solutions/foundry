use std::collections::BTreeMap;
use std::sync::LazyLock;

use foundry_proto::settings::{
    PersonaChange, PromptChange, PromptText, ReviewGateChange, ReviewGateSettings,
};
use serde::Deserialize;

pub const MAX_PROMPT_BYTES: usize = 16 * 1024;
pub const LAST_ONE: &str = "Keep at least one persona on.";
pub const NO_PROMPT: &str = "This needs a prompt.";
pub const TOO_LONG: &str = "A prompt can be 16 KB at most.";
pub const BUILT_IN_NOT_YET: &str = "The built-in review cannot be turned on in this version yet.";

pub struct Persona {
    pub id: &'static str,
    pub starts_on: bool,
}

const fn on(id: &'static str) -> Persona {
    Persona {
        id,
        starts_on: true,
    }
}

const fn off(id: &'static str) -> Persona {
    Persona {
        id,
        starts_on: false,
    }
}

pub const PERSONAS: [Persona; 11] = [
    on("bug-analyst"),
    on("blind-reader"),
    on("test-coverage"),
    off("test-integrity"),
    on("design-system"),
    on("spec-traceability"),
    on("technical-quality"),
    on("security"),
    on("reliability"),
    on("api-contract"),
    on("adversarial"),
];

#[derive(Deserialize)]
struct Worded {
    name: String,
    prompt: String,
}

#[derive(Deserialize)]
struct Prompts {
    personas: BTreeMap<String, Worded>,
    shared: String,
    checker: String,
}

static PROMPTS: LazyLock<Prompts> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../web/src/generated/review-prompts.json"
    ))
    .expect("the review prompts this build holds are read by its own tests")
});

impl Persona {
    pub fn of(id: &str) -> Option<&'static Self> {
        PERSONAS.iter().find(|persona| persona.id == id)
    }

    pub fn name(&self) -> &'static str {
        &PROMPTS.personas[self.id].name
    }

    pub fn prompt(&self) -> &'static str {
        &PROMPTS.personas[self.id].prompt
    }

    pub fn is_on(&self, held: &ReviewGateSettings) -> bool {
        held.personas
            .get(self.id)
            .and_then(|edit| edit.on)
            .unwrap_or(self.starts_on)
    }
}

pub fn shared_rules() -> &'static str {
    &PROMPTS.shared
}

pub fn checker() -> &'static str {
    &PROMPTS.checker
}

pub fn folded(held: &ReviewGateSettings, change: &ReviewGateChange) -> ReviewGateSettings {
    let mut next = held.clone();
    if let Some(built_in) = change.built_in {
        next.built_in = built_in;
    }
    for (id, sent) in &change.personas {
        let entry = next.personas.entry(id.clone()).or_default();
        if sent.on.is_some() {
            entry.on = sent.on;
        }
        take(&mut entry.prompt, sent.prompt.as_ref());
    }
    take(&mut next.shared, change.shared.as_ref());
    take(&mut next.checker, change.checker.as_ref());
    for (id, entry) in &mut next.personas {
        if let Some(persona) = Persona::of(id) {
            entry.on = entry.on.filter(|on| *on != persona.starts_on);
            drop_default(&mut entry.prompt, persona.prompt());
        }
    }
    next.personas.retain(|id, entry| {
        let untouched = Persona::of(id).is_none() && !change.personas.contains_key(id);
        untouched || !entry.is_default()
    });
    drop_default(&mut next.shared, shared_rules());
    drop_default(&mut next.checker, checker());
    next
}

fn take(held: &mut Option<PromptText>, sent: Option<&PromptChange>) {
    match sent {
        Some(PromptChange::Text(text)) => *held = Some(text.clone()),
        Some(PromptChange::Default) => *held = None,
        None => {}
    }
}

fn drop_default(held: &mut Option<PromptText>, default: &str) {
    if held.as_ref().is_some_and(|text| text.0.trim() == default) {
        *held = None;
    }
}

#[derive(Debug, PartialEq)]
pub struct Refused {
    pub why: &'static str,
    pub field: String,
}

pub fn refused(held: &ReviewGateSettings, change: &ReviewGateChange) -> Option<Refused> {
    if change.built_in == Some(true) {
        return Some(Refused {
            why: BUILT_IN_NOT_YET,
            field: "built_in".to_owned(),
        });
    }
    let texts = change
        .personas
        .iter()
        .map(|(id, sent)| (format!("personas.{id}.prompt"), sent.prompt.as_ref()))
        .chain([
            ("shared".to_owned(), change.shared.as_ref()),
            ("checker".to_owned(), change.checker.as_ref()),
        ]);
    for (field, sent) in texts {
        if let Some(why) = sent.and_then(bad_text) {
            return Some(Refused { why, field });
        }
    }
    let next = folded(held, change);
    let turned_off = change
        .personas
        .iter()
        .find(|(_, sent): &(_, &PersonaChange)| sent.on == Some(false));
    match turned_off {
        Some((id, _)) if !PERSONAS.iter().any(|persona| persona.is_on(&next)) => Some(Refused {
            why: LAST_ONE,
            field: format!("personas.{id}.on"),
        }),
        _ => None,
    }
}

fn bad_text(sent: &PromptChange) -> Option<&'static str> {
    match sent {
        PromptChange::Default => None,
        PromptChange::Text(text) if text.0.trim().is_empty() => Some(NO_PROMPT),
        PromptChange::Text(text) if text.0.len() > MAX_PROMPT_BYTES => Some(TOO_LONG),
        PromptChange::Text(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use foundry_proto::settings::PersonaEdit;

    use super::*;

    const STARTS_ON: [&str; 10] = [
        "bug-analyst",
        "blind-reader",
        "test-coverage",
        "design-system",
        "spec-traceability",
        "technical-quality",
        "security",
        "reliability",
        "api-contract",
        "adversarial",
    ];

    fn edited(edit: Option<&PersonaEdit>) -> Option<&str> {
        edit?.prompt.as_ref().map(|text| text.0.as_str())
    }

    fn text(text: &str) -> Option<PromptChange> {
        Some(PromptChange::Text(PromptText(text.to_owned())))
    }

    fn switch(ids: &[&str], on: bool) -> ReviewGateChange {
        let sent = PersonaChange {
            on: Some(on),
            prompt: None,
        };
        ReviewGateChange {
            personas: ids
                .iter()
                .map(|id| ((*id).to_owned(), sent.clone()))
                .collect(),
            ..ReviewGateChange::default()
        }
    }

    fn reword(id: &str, prompt: Option<PromptChange>) -> ReviewGateChange {
        let sent = PersonaChange { on: None, prompt };
        ReviewGateChange {
            personas: BTreeMap::from([(id.to_owned(), sent)]),
            ..ReviewGateChange::default()
        }
    }

    fn why(held: &ReviewGateSettings, change: &ReviewGateChange) -> Option<&'static str> {
        refused(held, change).map(|refused| refused.why)
    }

    #[test]
    fn the_table_holds_every_prompt_there_is_in_the_specs_order() {
        let names: Vec<&str> = PERSONAS.iter().map(Persona::name).collect();
        assert_eq!(
            names,
            [
                "Bug analyst",
                "Blind reader",
                "Test coverage",
                "Test integrity",
                "Design system",
                "Spec traceability",
                "Technical quality",
                "Security",
                "Reliability",
                "API contract",
                "Adversarial",
            ]
        );
        let mut ids: Vec<&str> = PERSONAS.iter().map(|persona| persona.id).collect();
        ids.sort_unstable();
        assert!(ids.iter().eq(PROMPTS.personas.keys()));
        assert!(
            PERSONAS
                .iter()
                .all(|persona| persona.prompt().starts_with("**"))
        );
        for text in [shared_rules(), checker()] {
            assert!(!text.is_empty() && !text.contains("\n---\n"));
        }
    }

    #[test]
    fn every_persona_starts_on_but_test_integrity() {
        let held = ReviewGateSettings::default();
        let on: Vec<&str> = PERSONAS
            .iter()
            .filter(|persona| persona.is_on(&held))
            .map(|persona| persona.id)
            .collect();
        assert_eq!(on, STARTS_ON);
    }

    #[test]
    fn only_what_differs_from_the_default_is_kept() {
        let held = ReviewGateSettings::default();
        let security = Persona::of("security").unwrap();
        let same = ReviewGateChange {
            shared: text(shared_rules()),
            checker: text(checker()),
            ..reword("security", text(&format!("\n{}\n", security.prompt())))
        };
        assert_eq!(folded(&held, &same), held);
        assert_eq!(folded(&held, &switch(&STARTS_ON, true)), held);
        assert_eq!(folded(&held, &switch(&["test-integrity"], false)), held);

        let next = folded(&held, &switch(&["security"], false));
        assert_eq!(next.personas["security"].on, Some(false));
        let next = folded(&next, &reword("security", text("Look for keys.")));
        assert_eq!(next.personas["security"].on, Some(false));
        assert_eq!(
            edited(next.personas.get("security")),
            Some("Look for keys.")
        );
        let next = folded(&next, &reword("security", Some(PromptChange::Default)));
        assert_eq!(edited(next.personas.get("security")), None);
        assert_eq!(folded(&next, &switch(&["security"], true)), held);
    }

    #[test]
    fn a_persona_this_build_does_not_know_is_left_as_it_is() {
        let strange = PersonaEdit {
            on: Some(true),
            prompt: Some(PromptText("Ask the future.".into())),
        };
        let held = ReviewGateSettings {
            personas: BTreeMap::from([
                ("from-a-later-build".to_owned(), strange),
                ("blank".to_owned(), PersonaEdit::default()),
            ]),
            ..ReviewGateSettings::default()
        };
        let next = folded(&held, &switch(&["security"], false));
        assert_eq!(folded(&next, &switch(&["security"], true)), held);
    }

    #[test]
    fn the_last_persona_that_is_on_stays_on() {
        let held = ReviewGateSettings::default();
        let all_but_one = switch(&STARTS_ON[1..], false);
        assert_eq!(refused(&held, &all_but_one), None);
        let held = folded(&held, &all_but_one);
        assert_eq!(
            refused(&held, &switch(&["bug-analyst"], false)),
            Some(Refused {
                why: "Keep at least one persona on.",
                field: "personas.bug-analyst.on".to_owned(),
            })
        );
        assert_eq!(
            why(&ReviewGateSettings::default(), &switch(&STARTS_ON, false)),
            Some(LAST_ONE)
        );

        let mut swap = switch(&["bug-analyst"], false);
        swap.personas
            .extend(switch(&["test-integrity"], true).personas);
        assert_eq!(refused(&held, &swap), None);

        let mut stranger = held.clone();
        let on = PersonaEdit {
            on: Some(true),
            prompt: None,
        };
        stranger.personas.insert("from-a-later-build".into(), on);
        assert_eq!(
            why(&stranger, &switch(&["bug-analyst"], false)),
            Some(LAST_ONE)
        );
    }

    #[test]
    fn a_text_is_refused_only_when_it_is_empty_or_over_16_kb() {
        let held = ReviewGateSettings::default();
        let most = "é".repeat(8 * 1024);
        assert_eq!(most.len(), 16_384);
        let over = format!("{most}x");
        type Carry = fn(Option<PromptChange>) -> ReviewGateChange;
        let changes: [(&str, Carry); 3] = [
            ("personas.security.prompt", |text| reword("security", text)),
            ("shared", |shared| ReviewGateChange {
                shared,
                ..ReviewGateChange::default()
            }),
            ("checker", |checker| ReviewGateChange {
                checker,
                ..ReviewGateChange::default()
            }),
        ];
        for (field, change) in changes {
            for (sent, why) in [
                ("", "This needs a prompt."),
                (" \n\t", "This needs a prompt."),
                (over.as_str(), "A prompt can be 16 KB at most."),
            ] {
                let field = field.to_owned();
                assert_eq!(
                    refused(&held, &change(text(sent))),
                    Some(Refused { why, field })
                );
            }
            assert_eq!(refused(&held, &change(text(&most))), None);
            assert_eq!(refused(&held, &change(text("x"))), None);
            assert_eq!(refused(&held, &change(Some(PromptChange::Default))), None);
        }
    }

    #[test]
    fn the_built_in_review_can_be_turned_off_but_not_yet_on() {
        let change = |built_in| ReviewGateChange {
            built_in: Some(built_in),
            ..ReviewGateChange::default()
        };
        let held = ReviewGateSettings {
            built_in: true,
            ..ReviewGateSettings::default()
        };
        assert_eq!(why(&held, &change(true)), Some(BUILT_IN_NOT_YET));
        assert_eq!(why(&held, &change(false)), None);
        assert!(folded(&held, &change(false)).is_default());
    }
}
