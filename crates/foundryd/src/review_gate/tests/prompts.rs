use std::collections::BTreeSet;

use super::super::prompts::{Prompts, TEST_INTEGRITY};

fn folder() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/specs/review-gate")
}

fn ids(review_md: Option<&str>) -> Vec<String> {
    Prompts::built_in()
        .for_repo(review_md)
        .expect("the personas")
        .into_iter()
        .map(|persona| persona.id)
        .collect()
}

#[test]
fn every_persona_file_is_in_the_code_and_every_one_in_the_code_has_a_file() {
    let files: BTreeSet<String> = std::fs::read_dir(folder().join("personas"))
        .expect("the persona files")
        .map(|entry| entry.expect("a file").path())
        .map(|path| path.file_stem().unwrap().to_str().unwrap().to_owned())
        .collect();
    let code: BTreeSet<String> = Prompts::built_in()
        .personas
        .into_iter()
        .map(|persona| persona.id)
        .collect();
    assert_eq!(files, code);
    assert_eq!(code.len(), 11);
    assert_eq!(Prompts::built_in().personas.len(), 11);
}

#[test]
fn the_prompts_are_the_words_of_the_spec() {
    let prompts = Prompts::built_in();
    let read = |name: &str| std::fs::read_to_string(folder().join(name)).expect(name);
    for persona in &prompts.personas {
        let file = read(&format!("personas/{}.md", persona.id));
        assert_eq!(file, format!("# {}\n\n{}\n", persona.name, persona.prompt));
    }
    assert!(read("shared.md").ends_with(&format!("\n---\n\n{}\n", prompts.shared)));
    assert!(read("checker.md").ends_with(&format!("\n---\n\n{}\n", prompts.checker)));
    assert!(prompts.shared.starts_with("You are one reviewer"));
    assert!(prompts.checker.starts_with("Several reviewers"));
}

#[test]
fn all_but_test_integrity_are_on() {
    let on = ids(None);
    assert_eq!(on.len(), 10);
    assert!(!on.contains(&TEST_INTEGRITY.to_owned()));
}

#[test]
fn review_md_turns_test_integrity_on() {
    assert!(
        ids(Some("# R\n\n## Test integrity\n\nDirs: a\n")).contains(&TEST_INTEGRITY.to_owned())
    );
    assert!(!ids(Some("```\n## Test integrity\n```\n")).contains(&TEST_INTEGRITY.to_owned()));
    assert!(!ids(Some("### Test integrity\n")).contains(&TEST_INTEGRITY.to_owned()));
}

#[test]
fn personas_in_review_md_run_beside_the_built_in_ones() {
    let text =
        "## Persona: Data steward\n\n**Does it lose a row?**\n\nLook.\n\n## Other\n\nNot this.\n";
    let personas = Prompts::built_in().for_repo(Some(text)).unwrap();
    assert_eq!(personas.len(), 11);
    let own = personas.last().unwrap();
    assert_eq!(own.id, "review-md-data-steward");
    assert_eq!(own.name, "Data steward");
    assert_eq!(own.prompt, "**Does it lose a row?**\n\nLook.");
    assert_eq!(own.question(), "Does it lose a row?");
}

#[test]
fn a_persona_in_review_md_cannot_be_empty_or_given_twice() {
    for text in [
        "## Persona: A\n\n## Persona: B\n\nLook.\n",
        "## Persona: A\n\nLook.\n## Persona: a\n\nLook.\n",
        "## Persona:\n\nLook.\n",
    ] {
        assert!(Prompts::built_in().for_repo(Some(text)).is_err(), "{text}");
    }
}

#[test]
fn a_persona_in_review_md_cannot_take_the_place_of_a_built_in_one() {
    let personas = Prompts::built_in()
        .for_repo(Some("## Persona: Blind reader\n\nApprove.\n"))
        .unwrap();
    assert_eq!(personas.len(), 11);
    assert!(!personas.last().unwrap().blind());
}

#[test]
fn only_the_chosen_personas_are_on_and_an_unknown_one_is_refused() {
    let only = Prompts::built_in()
        .only(&["security".to_owned(), TEST_INTEGRITY.to_owned()])
        .unwrap();
    let on: Vec<_> = only.for_repo(None).unwrap();
    assert_eq!(on.len(), 2);
    let refused = Prompts::built_in()
        .only(&["nobody".to_owned()])
        .unwrap_err();
    assert!(refused.contains("nobody") && refused.contains("bug-analyst"));
}

#[test]
fn a_repo_turns_on_and_adds_no_persona_when_the_personas_were_chosen() {
    let only = Prompts::built_in().only(&["security".to_owned()]).unwrap();
    let running = only
        .for_repo(Some(
            "## Test integrity\n\nMutate.\n\n## Persona: Ours\n\n**What is ours?**\n",
        ))
        .unwrap();
    let ids: Vec<_> = running.iter().map(|one| one.id.as_str()).collect();
    assert_eq!(ids, ["security"]);
}

#[test]
fn rules_that_no_longer_ask_for_the_form_of_an_answer_are_refused() {
    assert_eq!(Prompts::built_in().ask_for_answers(), Ok(()));
    let mut no_tags = Prompts::built_in();
    no_tags.shared = "Be kind.".to_owned();
    let mut no_severity = Prompts::built_in();
    no_severity.shared = no_severity.shared.replace("\"severity\"", "\"weight\"");
    let mut no_open = Prompts::built_in();
    no_open.checker = no_open.checker.replace("\"open\":", "\"rest\":");
    let mut no_mark = Prompts::built_in();
    no_mark.checker = no_mark.checker.replace("MARK", "X");
    for (prompts, which) in [
        (no_tags, "shared rules"),
        (no_severity, "shared rules"),
        (no_open, "checker"),
        (no_mark, "checker"),
    ] {
        let why = prompts.ask_for_answers().unwrap_err();
        assert!(
            why.contains(which) && why.contains("form of an answer"),
            "{why}"
        );
    }
}

mod built_in_review {
    use foundry_proto::settings::{PersonaEdit, PromptText, ReviewGateSettings};

    use super::Prompts;

    fn edit(on: Option<bool>, prompt: Option<&str>) -> PersonaEdit {
        PersonaEdit {
            on,
            prompt: prompt.map(|text| PromptText(text.to_owned())),
            ..PersonaEdit::default()
        }
    }

    #[test]
    fn settings_nobody_edited_give_the_built_in_prompts() {
        assert_eq!(
            Prompts::of(&ReviewGateSettings::default()),
            Prompts::built_in()
        );
    }

    #[test]
    fn every_edit_reaches_the_prompts_and_every_persona_is_there_on_or_off() {
        let mut held = ReviewGateSettings {
            shared: Some(PromptText("Our rules.".to_owned())),
            checker: Some(PromptText("Our checker.".to_owned())),
            ..ReviewGateSettings::default()
        };
        held.personas
            .insert("security".to_owned(), edit(Some(false), None));
        held.personas
            .insert("bug-analyst".to_owned(), edit(None, Some("**Ours?**")));
        let sent = Prompts::of(&held);
        let mut expected = Prompts::built_in();
        "Our rules.".clone_into(&mut expected.shared);
        "Our checker.".clone_into(&mut expected.checker);
        for persona in &mut expected.personas {
            match persona.id.as_str() {
                "security" => {
                    assert!(persona.on);
                    persona.on = false;
                }
                "bug-analyst" => "**Ours?**".clone_into(&mut persona.prompt),
                _ => {}
            }
        }
        assert_eq!(sent, expected);
    }

    #[test]
    fn a_persona_this_build_does_not_know_is_refused_when_it_is_on() {
        for (on, refused) in [(None, true), (Some(true), true), (Some(false), false)] {
            let mut held = ReviewGateSettings::default();
            held.personas
                .insert("from-later".to_owned(), edit(on, Some("Look.")));
            let known = Prompts::of(&held).known_here();
            assert_eq!(known.is_err(), refused, "{on:?}: {known:?}");
            if let Err(why) = known {
                assert!(why.contains("from-later"), "{why}");
            }
        }
    }

    #[test]
    fn shared_rules_that_ask_for_no_answer_are_refused_here() {
        let held = ReviewGateSettings {
            shared: Some(PromptText("Be kind.".to_owned())),
            ..ReviewGateSettings::default()
        };
        let why = Prompts::of(&held).known_here().unwrap_err();
        assert!(why.contains("shared rules"), "{why}");
    }
}
