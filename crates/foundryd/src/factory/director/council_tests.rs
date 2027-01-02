use super::*;

const ASKED: &str = "I am not sure.\n\nquestion: Which colour does the flag take?\nchoice: Green\nchoice:  Amber \nleaning: 2\nwhy: The logo is amber.\nFACTORY-DIRECTOR: council\n";

fn question() -> Outcome {
    Outcome::Council {
        question: "Which colour does the flag take?".into(),
        choices: vec!["Green".into(), "Amber".into()],
        leaning: 2,
        why: "The logo is amber.".into(),
    }
}

fn reason(outcome: Outcome) -> String {
    match outcome {
        Outcome::Person { reason } => reason,
        other => panic!("not left for a person: {other:?}"),
    }
}

#[test]
fn a_council_line_gives_the_question_above_it() {
    assert_eq!(answer(ASKED), question());
}

#[test]
fn a_question_the_council_cannot_vote_on_goes_to_a_person() {
    let with = |from: &str, to: &str| reason(answer(&ASKED.replace(from, to)));
    assert_eq!(
        with("question: Which colour does the flag take?\n", ""),
        "the director asked the council with no single question line"
    );
    assert_eq!(
        with(
            "choice: Green\n",
            "question: And which size?\nchoice: Green\n"
        ),
        "the director asked the council with no single question line"
    );
    let choices = "the director asked the council without two to four choices";
    assert_eq!(with("choice: Green\n", ""), choices);
    assert_eq!(
        with(
            "choice: Green\n",
            "choice: a\nchoice: b\nchoice: c\nchoice: d\n"
        ),
        choices
    );
    let leaning = "the director asked the council with no leaning to one of its choices";
    for wrong in ["leaning: 0\n", "leaning: 3\n", "leaning: Amber\n", ""] {
        assert_eq!(with("leaning: 2\n", wrong), leaning, "{wrong:?}");
    }
    assert_eq!(
        with("why: The logo is amber.\n", "why:\n"),
        "the director asked the council and did not say why it leans as it does"
    );
}

#[test]
fn four_choices_are_a_question() {
    let four = ASKED.replace("choice: Green\n", "choice: a\nchoice: b\nchoice: c\n");
    let Outcome::Council { choices, .. } = answer(&four) else {
        panic!("four choices are a question");
    };
    assert_eq!(choices, ["a", "b", "c", "Amber"]);
}

#[test]
fn a_project_that_asks_first_takes_no_answer_before_the_council() {
    let answered = Outcome::Answer {
        text: "Use green.".into(),
        citations: vec![Citation::Issue],
    };
    assert_eq!(
        reason(allowed(answered.clone(), Some(Council::First))),
        "the director answered before the council was asked"
    );
    for council in [
        None,
        Some(Council::Unranked),
        Some(Council::Decided {
            question: "q",
            choice: "c",
        }),
    ] {
        assert_eq!(allowed(answered.clone(), council), answered, "{council:?}");
    }
}

#[test]
fn a_session_asks_the_council_only_when_it_may() {
    for council in [Council::First, Council::Unranked] {
        assert_eq!(allowed(question(), Some(council)), question());
    }
    assert_eq!(reason(allowed(question(), None)), NO_LAST_LINE);
    assert_eq!(
        reason(allowed(
            question(),
            Some(Council::Decided {
                question: "q",
                choice: "c",
            })
        )),
        "the director asked the council again after it decided"
    );
}

#[test]
fn a_reason_for_a_person_stands_whatever_the_council_is_asked() {
    let left = Outcome::Person {
        reason: "it needs a new issue".into(),
    };
    for council in [None, Some(Council::First), Some(Council::Unranked)] {
        assert_eq!(allowed(left.clone(), council), left);
    }
}

#[test]
fn a_session_that_asks_first_is_offered_no_answer_line() {
    let message = first_message(Some(Council::First));
    assert!(message.contains("two lines, and nothing after it:\n\nFACTORY-DIRECTOR: council\nFACTORY-DIRECTOR: person: <reason>\n\n"));
    assert!(!message.contains(ANSWER_LINE));
    assert!(message.contains("This project asks its council before you answer."));
    assert!(!message.contains(UNRANKED));
}

#[test]
fn an_unsure_session_is_offered_the_council_for_options_the_issue_does_not_rank() {
    let message = first_message(Some(Council::Unranked));
    assert!(message.contains("three lines, and nothing after it:\n\nFACTORY-DIRECTOR: answer\nFACTORY-DIRECTOR: council\nFACTORY-DIRECTOR: person: <reason>\n\n"));
    assert!(message.contains("When the question is a product choice between options the issue does not rank, put it to the council."));
    assert!(message.contains(
        "question: <the question, with what a reader needs to choose>\nchoice: <one option>\n"
    ));
    assert!(!message.contains(UNRANKED));
}

#[test]
fn a_session_after_the_decision_reads_it_and_is_offered_no_council() {
    let council = Some(Council::Decided {
        question: "Which colour?",
        choice: "Amber",
    });
    let message = first_message(council);
    assert!(!message.contains(COUNCIL_LINE));
    assert!(message.contains("Draft the answer that carries that choice out."));
    let request = Request {
        issue: 7.into(),
        title: "A flag",
        issue_body: "Add a flag.",
        instructor_comments: &[],
        pull_request: None,
        question: "Green or amber?",
        learnings: &[],
        council,
    };
    let text = body(&request);
    let decision = text
        .split("\n## The council's decision\n")
        .nth(1)
        .expect("the decision has its section");
    assert!(decision.contains(&unverified_block("Which colour?")));
    assert!(decision.contains(&unverified_block("Amber")));
    for council in [None, Some(Council::First), Some(Council::Unranked)] {
        assert!(!body(&Request { council, ..request }).contains("council"));
    }
}
