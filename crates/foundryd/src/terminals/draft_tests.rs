use super::{Draft, Held, Line};

fn after(chunks: &[&[u8]]) -> Held {
    let mut draft = Draft::default();
    for chunk in chunks {
        draft.typed(chunk);
    }
    draft.held
}

fn rest(draft: &mut Draft) {
    if let Some(turn) = draft.settled() {
        draft.rested(turn);
    }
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

fn held_after_each(draft: &mut Draft, prompts: usize) -> Vec<Held> {
    (0..prompts)
        .map(|_| {
            draft.prompted();
            draft.held
        })
        .collect()
}

#[test]
fn a_command_entered_after_a_line_outlasts_that_lines_prompt() {
    for command in [
        &b"/model\r"[..],
        b" /model\r",
        b"\x1b[200~/model\x1b[201~\r",
    ] {
        let mut draft = Draft::default();
        draft.typed(b"one\r");
        draft.typed(command);
        assert_eq!(held_after_each(&mut draft, 1), [Held::Sent], "{command:?}");
        rest(&mut draft);
        assert_eq!(draft.held, Held::Sent);
        draft.typed(b"two\r");
        assert_eq!(held_after_each(&mut draft, 1), [Held::Clear]);
    }
}

#[test]
fn a_line_that_may_be_a_command_outlasts_the_prompt_before_it() {
    for line in [&b"\x1b[A"[..], b"/mo\t", b"fix\x17/model", b"model\x01/"] {
        let mut draft = Draft::default();
        draft.typed(b"one\r");
        draft.typed(line);
        draft.typed(b"\r");
        assert_eq!(
            held_after_each(&mut draft, 2),
            [Held::Sent, Held::Clear],
            "{line:?}"
        );
    }
}

#[test]
fn a_command_behind_two_lines_waits_for_both_their_prompts_and_one_more() {
    let mut draft = Draft::default();
    draft.typed(b"see a/b\r");
    draft.typed(b"two\r");
    draft.typed(b"/model\r");
    assert_eq!(
        held_after_each(&mut draft, 3),
        [Held::Sent, Held::Sent, Held::Clear]
    );

    draft.typed(b"one\r");
    draft.typed(b"two\r");
    draft.prompted();
    draft.typed(b"/model\r");
    assert_eq!(
        held_after_each(&mut draft, 2),
        [Held::Sent, Held::Clear],
        "entered after the first prompt"
    );
}

#[test]
fn text_typed_after_a_queued_command_stays_behind_it() {
    let mut draft = Draft::default();
    draft.typed(b"one\r");
    draft.typed(b"/model\r");
    draft.typed(b"half");
    assert_eq!(
        held_after_each(&mut draft, 2),
        [Held::SentThenTyped, Held::Typed]
    );
}

#[test]
fn the_prompt_entered_after_a_command_ends_its_hold() {
    for choice in [&b""[..], b"\r", b"\x1b[B\r", b"\x1b[B\x1b[B\r\r"] {
        let mut draft = Draft::default();
        draft.typed(b"/model\r");
        draft.typed(choice);
        draft.typed(b"one\r");
        assert_eq!(held_after_each(&mut draft, 1), [Held::Clear], "{choice:?}");
    }
}

#[test]
fn a_new_conversation_ends_the_hold_of_the_command_that_began_it_and_no_other() {
    for choice in [&b""[..], b"\x1b[B\r", b"old work\r"] {
        let mut draft = Draft::default();
        draft.typed(b"/resume\r");
        draft.typed(choice);
        draft.handled();
        assert_eq!(draft.held, Held::Clear, "{choice:?}");
        rest(&mut draft);
        assert!(draft.is_clear(), "{choice:?}");
    }

    let mut draft = Draft::default();
    draft.typed(b"/clear\r");
    draft.typed(b"/model\r");
    draft.handled();
    assert_eq!(draft.held, Held::Sent);
}

#[test]
fn lines_taken_as_one_prompt_hold_back_nothing_once_the_session_rests() {
    let mut draft = Draft::default();
    draft.typed(b"one\r");
    draft.typed(b"two\r");
    draft.typed(b"three\r");
    draft.prompted();
    assert!(!draft.is_clear());
    rest(&mut draft);
    assert!(draft.is_clear());
    draft.typed(b"/model\r");
    assert_eq!(held_after_each(&mut draft, 1), [Held::Clear]);

    draft.typed(b"one\r");
    rest(&mut draft);
    assert_eq!(draft.held, Held::Sent, "its prompt is still to come");
}

#[test]
fn a_line_still_queued_at_a_turns_end_is_held_until_its_own_prompt() {
    let mut draft = Draft::default();
    draft.typed(b"one\r");
    draft.typed(b"two\r");
    draft.prompted();
    let turn = draft.settled();
    assert_eq!(draft.held, Held::Clear);
    assert!(!draft.is_clear(), "the next prompt is the second line's");
    draft.prompted();
    assert!(draft.is_clear());

    draft.typed(b"three\r");
    draft.rested(turn.unwrap());
    assert_eq!(draft.held, Held::Sent);
    draft.prompted();
    assert!(draft.is_clear());
}

#[test]
fn a_command_behind_a_line_still_queued_at_a_turns_end_outlasts_that_lines_prompt() {
    let mut draft = Draft::default();
    draft.typed(b"one\r");
    draft.typed(b"two\r");
    draft.typed(b"three\r");
    draft.prompted();
    draft.settled();
    draft.prompted();
    draft.typed(b"/model\r");
    draft.prompted();
    assert_eq!(draft.held, Held::Sent);
}

#[test]
fn lines_taken_as_one_prompt_do_not_lengthen_the_hold_of_a_command_behind_them() {
    let mut draft = Draft::default();
    draft.typed(b"one\r");
    draft.typed(b"two\r");
    draft.typed(b"three\r");
    draft.typed(b"/model\r");
    draft.prompted();
    rest(&mut draft);
    assert_eq!(held_after_each(&mut draft, 1), [Held::Clear]);
    assert!(draft.is_clear());
}

#[test]
fn a_rest_drops_only_the_lines_entered_before_it() {
    let mut draft = Draft::default();
    draft.typed(b"one\r");
    draft.typed(b"two\r");
    draft.prompted();
    let turn = draft.settled().unwrap();
    draft.typed(b"three\r");
    draft.typed(b"/model\r");
    draft.rested(turn);
    assert_eq!(
        held_after_each(&mut draft, 2),
        [Held::Sent, Held::Clear],
        "the third line's own prompt does not end the command's hold"
    );

    draft.typed(b"/clear\r");
    draft.typed(b"four\r");
    let turn = draft.settled().unwrap();
    draft.handled();
    draft.typed(b"five\r");
    draft.typed(b"/model\r");
    draft.rested(turn);
    assert_eq!(held_after_each(&mut draft, 1), [Held::Sent]);
}

#[test]
fn a_session_that_goes_on_before_it_rests_keeps_its_queued_lines() {
    let mut draft = Draft::default();
    draft.typed(b"one\r");
    draft.typed(b"two\r");
    draft.prompted();
    let turn = draft.settled().unwrap();
    draft.roused();
    draft.rested(turn);
    assert!(!draft.is_clear());
    let again = draft.settled().unwrap();
    draft.rested(turn);
    assert!(!draft.is_clear(), "the first turn's rest was broken");
    draft.rested(again);
    assert!(draft.is_clear());
}

#[test]
fn each_path_line_left_over_from_a_joined_prompt_takes_one_more_prompt() {
    let mut draft = Draft::default();
    draft.typed(b"also run the tests\r");
    draft.typed(b"fix src/main.rs\r");
    draft.typed(b"fix src/lib.rs\r");
    let mut clear = Vec::new();
    for next in [&b"one\r"[..], b"two\r", b""] {
        draft.prompted();
        rest(&mut draft);
        clear.push(draft.is_clear());
        draft.typed(next);
    }
    assert_eq!(clear, [false, false, true]);
}

#[test]
fn prompts_sent_before_a_rest_are_counted_as_the_lines_ahead_of_a_command() {
    let prompts_until_clear = |rests_first: bool| {
        let mut draft = Draft::default();
        draft.typed(b"one\r");
        draft.typed(b"two\r");
        draft.typed(b"three\r");
        draft.typed(b"/model\r");
        draft.prompted();
        if rests_first {
            rest(&mut draft);
        }
        let mut more = 0;
        while !draft.is_clear() && more < 9 {
            draft.typed(b"next\r");
            draft.prompted();
            rest(&mut draft);
            more += 1;
        }
        more
    };
    assert_eq!(prompts_until_clear(true), 1);
    assert_eq!(prompts_until_clear(false), 2);
}

#[test]
fn a_dialogs_enter_keeps_what_was_typed_before_the_dialog_as_it_was() {
    let mut draft = Draft::default();
    draft.typed(b"one\r");
    draft.typed(b"/mo");
    draft.asking();
    draft.typed(b"\r");
    draft.typed(b"del\r");
    draft.prompted();
    assert_eq!(draft.held, Held::Sent);

    let mut draft = Draft::default();
    draft.typed(b"/mo");
    draft.asking();
    draft.typed(b"\r");
    draft.typed(b"del\r");
    assert_eq!(draft.waiting, [Line::Command]);
}

#[test]
fn a_command_a_new_daemon_sees_first_is_not_settled_by_an_earlier_lines_prompt() {
    let mut draft = Draft::unknown();
    draft.typed(b"/model\r");
    assert_eq!(held_after_each(&mut draft, 2), [Held::Sent, Held::Sent]);
    draft.typed(b"one\r");
    assert_eq!(held_after_each(&mut draft, 1), [Held::Clear]);

    let mut draft = Draft::unknown();
    draft.typed(b"/clear\r");
    draft.handled();
    assert!(draft.is_clear());
}

#[test]
fn words_typed_into_a_dialog_are_no_part_of_the_next_line() {
    let mut draft = Draft::default();
    draft.typed(b"one\r");
    draft.asking();
    draft.typed(b"do it another way\r");
    draft.typed(b"/model\r");
    assert_eq!(held_after_each(&mut draft, 1), [Held::Sent]);
}

#[test]
fn a_new_conversation_ends_the_hold_of_the_commands_before_the_one_that_began_it() {
    for began in [
        &b"/clear\r"[..],
        b"/clear\t\r",
        b" /clear soon\r",
        b"/new\r",
        b"/resume\r",
        b"\x1b[200~/clear\x1b[201~\r",
    ] {
        let mut draft = Draft::default();
        draft.typed(b"/help\r");
        draft.typed(began);
        draft.handled();
        assert!(draft.is_clear(), "{began:?}");
    }
}

#[test]
fn a_command_not_known_to_begin_a_conversation_ends_no_hold_but_the_first() {
    for other in [&b"/model\r"[..], b"/clearly\r", b"/clear\x1b[B\r"] {
        let mut draft = Draft::default();
        draft.typed(b"/help\r");
        draft.typed(other);
        draft.handled();
        assert_eq!(draft.held, Held::Sent, "{other:?}");
    }
}
