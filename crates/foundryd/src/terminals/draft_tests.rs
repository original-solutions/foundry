use super::{Draft, Held};

fn after(chunks: &[&[u8]]) -> Held {
    let mut draft = Draft::default();
    for chunk in chunks {
        draft.typed(chunk);
    }
    draft.held
}

#[test]
fn half_a_line_is_held_until_the_agent_takes_the_prompt() {
    let mut draft = Draft::default();
    draft.typed(b"half a li");
    assert_eq!(draft.held, Held::Typed);
    draft.typed(b"ne\r");
    assert_eq!(draft.held, Held::Sent);
    assert!(!draft.is_clear());
    draft.prompted();
    assert!(draft.is_clear());
}

#[test]
fn text_typed_after_enter_is_still_held_once_the_first_prompt_is_taken() {
    let mut draft = Draft::default();
    draft.typed(b"one\r");
    draft.typed(b"tw");
    assert_eq!(draft.held, Held::SentThenTyped);
    draft.prompted();
    assert_eq!(draft.held, Held::Typed);
}

#[test]
fn a_line_the_daemon_sent_leaves_what_a_person_types_after_it_held() {
    let mut draft = Draft::default();
    draft.sent();
    draft.typed(b"x");
    draft.prompted();
    assert_eq!(draft.held, Held::Typed);
}

#[test]
fn an_enter_in_an_empty_box_and_a_deletion_hold_nothing() {
    for keys in [&b"\r"[..], b"\x7f", b"\x08", b"\x1b", b"\x03", b"\x15"] {
        assert_eq!(after(&[keys]), Held::Clear, "{keys:?}");
    }
}

#[test]
fn a_deletion_does_not_prove_the_box_is_empty() {
    assert_eq!(after(&[b"ab", b"\x7f\x7f"]), Held::Typed);
    assert_eq!(after(&[b"ab", b"\x03"]), Held::Typed);
}

#[test]
fn what_the_terminal_reports_by_itself_is_not_typing() {
    for keys in [
        &b"\x1b[I"[..],
        b"\x1b[O",
        b"\x1b[<0;12;4M",
        b"\x1b[<0;12;4m",
        b"\x1b[M !!",
        b"\x1b[12;40R",
        b"\x1b[?1;2c",
        b"\x1b[?2026;2$y",
        b"\x1b[?0u",
        b"\x1b]11;rgb:1a/1a/1a\x07",
        b"\x1b]11;rgb:1a/1a/1a\x1b\\",
        b"\x1bP>|xterm.js(5.5.0)\x1b\\",
    ] {
        assert_eq!(after(&[keys]), Held::Clear, "{keys:?}");
    }
}

#[test]
fn a_report_does_not_hide_the_text_after_it() {
    assert_eq!(after(&[b"\x1b[Iab"]), Held::Typed);
    assert_eq!(after(&[b"\x1b]11;rgb:1/1/1\x1b\\a"]), Held::Typed);
    assert_eq!(after(&[b"\x1b]11;rgb:1/1/1\x07a"]), Held::Typed);
    assert_eq!(after(&[b"\x1b[M !!a"]), Held::Typed);
}

#[test]
fn a_cursor_key_holds_nothing_and_a_history_key_does() {
    for keys in [
        &b"\x1b[C"[..],
        b"\x1b[D",
        b"\x1bOH",
        b"\x1b[F",
        b"\x1b[5~",
        b"\x1b[1;5C",
        b"\x1b[Z",
    ] {
        assert_eq!(after(&[keys]), Held::Clear, "{keys:?}");
    }
    for keys in [&b"\x1b[A"[..], b"\x1bOB", b"\t", b"\x10", b"\x19", b"\x16"] {
        assert_eq!(after(&[keys]), Held::Typed, "{keys:?}");
    }
}

#[test]
fn a_new_line_in_the_box_is_not_an_enter() {
    for keys in [&b"ab\x1b\r"[..], b"ab\n", b"ab\\\r", b"ab\x1b[13;2u"] {
        assert_eq!(after(&[keys]), Held::Typed, "{keys:?}");
    }
    assert_eq!(after(&[b"ab\\", b"\r"]), Held::Typed);
    assert_eq!(after(&[b"ab\\", b"\r", b"\r"]), Held::Sent);
    assert_eq!(after(&[b"ab\\c\r"]), Held::Sent);
}

#[test]
fn a_pasted_new_line_sends_nothing_even_when_the_paste_comes_in_parts() {
    assert_eq!(after(&[b"\x1b[200~a\rb\r\x1b[201~"]), Held::Typed);
    assert_eq!(after(&[b"\x1b[200~a\r", b"b\r"]), Held::Typed);
    assert_eq!(after(&[b"\x1b[200~a\r", b"b\x1b[201~", b"\r"]), Held::Sent);
    assert_eq!(after(&[b"\x1b[200~\x1b[201~"]), Held::Clear);
}

#[test]
fn a_dialogs_answer_is_not_a_draft() {
    for answer in [
        &[&b"1"[..]][..],
        &[b"\r"],
        &[b"\x1b[B", b"\x1b[B", b"\r"],
        &[b"\t", b" ", b"\r"],
        &[b"\x1b"],
        &[b"y"],
    ] {
        let mut draft = Draft::default();
        draft.asking();
        for chunk in answer {
            draft.typed(chunk);
        }
        draft.answered();
        assert!(draft.is_clear(), "{answer:?}");
    }
}

#[test]
fn words_typed_into_a_dialog_are_sent_by_its_enter() {
    let mut draft = Draft::default();
    draft.asking();
    draft.typed(b"do it another way");
    assert_eq!(draft.held, Held::Typed);
    draft.typed(b"\r");
    assert_eq!(draft.held, Held::Clear);
}

#[test]
fn a_draft_from_before_a_dialog_is_still_held_after_its_answer() {
    let mut draft = Draft::default();
    draft.typed(b"half");
    draft.asking();
    draft.typed(b"\r");
    assert_eq!(draft.held, Held::Typed);
}

#[test]
fn text_typed_after_the_answer_and_before_the_agent_goes_on_is_held() {
    for answer in [&b"1"[..], b"\r", b"\x1b"] {
        let mut draft = Draft::default();
        draft.asking();
        draft.typed(answer);
        draft.typed(b"2");
        draft.typed(b" more");
        draft.answered();
        assert_eq!(draft.held, Held::Typed, "{answer:?}");
    }
}

#[test]
fn a_draft_a_new_daemon_cannot_see_is_held_until_a_line_it_saw_sent_is_taken() {
    let mut draft = Draft::unknown();
    assert_eq!(draft.held, Held::Unseen);
    draft.handled();
    assert_eq!(draft.held, Held::Unseen);
    draft.prompted();
    assert_eq!(draft.held, Held::Unseen);
    draft.typed(b"\r");
    assert_eq!(draft.held, Held::Sent);
    draft.prompted();
    assert!(draft.is_clear());
}

#[test]
fn half_a_line_typed_after_two_queued_lines_is_held_through_both_their_prompts() {
    let mut draft = Draft::default();
    draft.typed(b"one\r");
    draft.typed(b"two\r");
    draft.typed(b"half");
    draft.prompted();
    assert_eq!(draft.held, Held::Typed);
    draft.prompted();
    assert_eq!(draft.held, Held::Typed);
    draft.typed(b" a line\r");
    draft.prompted();
    assert!(draft.is_clear());
}

#[test]
fn an_enter_a_terminal_reports_as_a_key_sends_the_line() {
    for enter in [&b"\x1b[13u"[..], b"\x1b[13;1u", b"\x1bOM"] {
        assert_eq!(after(&[b"ab", enter]), Held::Sent, "{enter:?}");
    }
}

#[test]
fn a_command_the_agent_handled_itself_leaves_only_what_was_typed_after_it() {
    let mut draft = Draft::default();
    draft.typed(b"/clear\r");
    assert_eq!(draft.held, Held::Sent);
    draft.handled();
    assert!(draft.is_clear());

    draft.typed(b"half");
    draft.handled();
    assert_eq!(draft.held, Held::Typed);

    draft.typed(b" a line\r");
    draft.prompted();
    assert!(draft.is_clear());
    draft.typed(b"/clear\r");
    draft.typed(b"half");
    draft.handled();
    assert_eq!(draft.held, Held::Typed);
}
