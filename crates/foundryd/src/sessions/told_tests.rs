use super::*;
use crate::secrets::MemorySecrets;

const MINUTE: u64 = 60_000;

fn typed() -> Told {
    Told {
        at: 1_000,
        wants: true,
        ..Told::default()
    }
}

#[test]
fn a_typed_message_no_prompt_hook_confirms_is_not_taken_after_a_minute_of_idling() {
    let told = typed();
    let idle = Some(SessionState::Idle);
    let working = Some(SessionState::Working);
    assert_eq!(told.heard(idle, 1_000 + MINUTE - 1), Heard::Typed);
    assert_eq!(
        told.heard(idle, 1_000 + MINUTE),
        Heard::Unsure(NOT_TAKEN.into())
    );
    assert_eq!(told.heard(working, 1_000 + MINUTE), Heard::Typed);
    assert_eq!(
        told.heard(working, 1_000 + 30 * MINUTE),
        Heard::Unsure(NOT_TAKEN.into())
    );
    assert_eq!(told.heard(None, 1_000), Heard::Unsure(ENDED_UNTAKEN.into()));
}

#[test]
fn an_answer_is_kept_past_the_session_s_end_and_a_later_turn_does_not_replace_it() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join(TOLD);
    write(&home, "a", &typed()).unwrap();
    let turn = |text: &str| note(&home, |told| told.turn_ended(text)).unwrap();
    turn("the turn before");
    assert_eq!(read(&file(&home, "a")).unwrap(), Some(typed()));
    note(&home, |told| told.prompts += 1).unwrap();
    turn("the answer");
    turn("a later turn");
    let told = read(&file(&home, "a")).unwrap().unwrap();
    assert_eq!(told.heard(None, 0), Heard::Answered("the answer".into()));
}

#[test]
fn a_session_that_ended_before_its_answer_leaves_it_unsure_only_when_one_was_asked_for() {
    let taken = Told {
        prompts: 1,
        ..typed()
    };
    let unasked = Told {
        wants: false,
        ..taken.clone()
    };
    assert_eq!(taken.heard(None, 0), Heard::Unsure(ENDED_UNANSWERED.into()));
    assert_eq!(taken.heard(Some(SessionState::Working), 0), Heard::Sent);
    assert_eq!(unasked.heard(None, 0), Heard::Sent);
}

#[test]
fn a_background_notice_is_no_prompt_and_every_way_a_turn_ends_is_one() {
    assert!(Heeded::of(Hook::UserPromptSubmit, "", None, true).is_none());
    assert!(matches!(
        Heeded::of(Hook::UserPromptSubmit, "", None, false),
        Some(Heeded::Prompt)
    ));
    for hook in [Hook::Stop, Hook::StopAwaitingBackground, Hook::StopFailure] {
        for (text, error, said) in [
            ("done", None, "done"),
            (" ", None, "The turn ended with no text."),
            (
                "",
                Some("overloaded"),
                "The turn ended with an error: overloaded",
            ),
        ] {
            let Some(Heeded::TurnEnd(end)) = Heeded::of(hook, text, error, false) else {
                panic!("{hook:?} ends a turn");
            };
            assert_eq!(end, said);
        }
    }
    assert!(Heeded::of(Hook::SessionStart, "", None, false).is_none());
}

#[test]
fn a_key_names_one_file_of_its_folder() {
    assert!(is_a_key("00000000-0000-0000-0000-000000000001-4-0"));
    for bad in ["", "..", "a/b", "a.b", "a\0b", &"a".repeat(201)] {
        assert!(!is_a_key(bad), "{bad:?}");
    }
}

#[test]
fn an_answer_past_its_limit_keeps_its_end() {
    let hider = Hider {
        memory: Vec::new(),
        secrets: Some(Arc::new(MemorySecrets::default())),
    };
    let text = format!("start{}", "a".repeat(ANSWER_LIMIT));
    let kept = kept(&hider, &text);
    assert_eq!(kept.len(), ANSWER_LIMIT);
    assert!(!kept.contains("start"));
}

#[test]
fn a_turn_two_prompts_went_into_is_no_answer() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join(TOLD);
    let unasked = Told {
        wants: false,
        ..typed()
    };
    write(&home, "a", &typed()).unwrap();
    write(&home, "b", &unasked).unwrap();
    for _ in 0..2 {
        note(&home, |told| told.prompts += 1).unwrap();
    }
    note(&home, |told| told.turn_ended("which of them")).unwrap();
    let heard = |key: &str| {
        let told = read(&file(&home, key)).unwrap().unwrap();
        told.heard(Some(SessionState::Idle), 0)
    };
    assert_eq!(heard("a"), Heard::Unsure(ANOTHER_PROMPT.into()));
    assert_eq!(heard("b"), Heard::Sent);
}

#[test]
fn a_folder_is_held_open_for_a_day_after_its_last_message() {
    let dir = tempfile::tempdir().unwrap();
    let session = SessionId::random();
    let day = 24 * 60 * MINUTE;
    assert!(!holds_open(dir.path(), session, 1_000));
    let home = folder(dir.path(), session).join(TOLD);
    write(&home, "a", &Told::default()).unwrap();
    write(&home, "b", &typed()).unwrap();
    assert!(holds_open(dir.path(), session, 1_000 + day - 1));
    assert!(!holds_open(dir.path(), session, 1_000 + day));
}
