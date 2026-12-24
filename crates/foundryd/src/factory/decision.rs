use super::arbiter::{Ruling, Verdict, for_github};
use super::text::{code_block, sanitize};
use foundry_proto::factory::RunId;
use serde::{Deserialize, Serialize};

pub const QUESTION_LINE: &str = "FACTORY-QUESTION: ";
pub const CHOICE_LINE: &str = "FACTORY-CHOICE: ";
pub const TEXT_LIMIT: usize = 300;
pub const ANSWER_LIMIT: usize = 4_000;
pub const FEWEST_CHOICES: usize = 2;
pub const MOST_CHOICES: usize = 4;
pub const NO_CHANGE: &str = "No change is needed.";
pub const SEND_BACK: &str = "Send it back with an instruction.";
pub const MARKER_PREFIX: &str = "<!-- foundry-decision";
const INSTRUCTION: &str = "<instruction>";
const REASON: &str = "<reason>";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChoiceKind {
    Settle,
    Fix,
}

impl ChoiceKind {
    pub fn word(self) -> &'static str {
        match self {
            Self::Settle => "settle",
            Self::Fix => "fix",
        }
    }

    fn from_word(word: &str) -> Option<Self> {
        [Self::Settle, Self::Fix]
            .into_iter()
            .find(|kind| word.eq_ignore_ascii_case(kind.word()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub kind: ChoiceKind,
    pub text: String,
}

impl Choice {
    fn new(kind: ChoiceKind, text: &str) -> Self {
        Self {
            kind,
            text: text.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    pub text: String,
    pub choices: Vec<Choice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decided {
    pub id: String,
    pub stands: bool,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    pub k: u32,
    pub head: String,
    pub pr: u64,
    pub url: String,
    pub questions: Vec<Question>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decided: Vec<Decided>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub id: String,
    pub kind: ChoiceKind,
    pub text: String,
    pub by: String,
}

pub fn questions(_last_message: &str, _rulings: &[Ruling]) -> Vec<Question> {
    Vec::new()
}

pub fn complete(_asked: Vec<Question>, _rulings: &[Ruling]) -> Vec<Question> {
    Vec::new()
}

pub fn decided(_rulings: &[Ruling]) -> Vec<Decided> {
    Vec::new()
}

pub fn marker(_run: &RunId) -> String {
    String::new()
}

pub fn is_marker(_line: &str) -> bool {
    false
}

pub fn comment(_asked: &Asked, _notes: &[String]) -> String {
    String::new()
}

pub fn pointer(_asked: &Asked, _open: &[&Question]) -> String {
    String::new()
}

pub fn answers(_comments: &[(&str, &str)], _questions: &[Question]) -> Vec<Answer> {
    Vec::new()
}

pub fn open<'a>(_questions: &'a [Question], _answers: &[Answer]) -> Vec<&'a Question> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://github.com/original-solutions/foundry/pull/2117";
    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

    fn run() -> RunId {
        RunId::new("original-solutions/foundry", 2098, 3).unwrap()
    }

    fn ruling(id: &str, verdict: Verdict, reason: &str) -> Ruling {
        Ruling {
            id: id.into(),
            verdict,
            reason: reason.into(),
        }
    }

    fn unsure(id: &str) -> Ruling {
        ruling(id, Verdict::Unsure, "it is a product decision")
    }

    fn settle(text: &str) -> Choice {
        Choice::new(ChoiceKind::Settle, text)
    }

    fn fix(text: &str) -> Choice {
        Choice::new(ChoiceKind::Fix, text)
    }

    fn question(id: &str, choices: Vec<Choice>) -> Question {
        Question {
            id: id.into(),
            text: format!("What should happen to {id}?"),
            choices,
        }
    }

    fn asked(questions: Vec<Question>, decided: Vec<Decided>) -> Asked {
        Asked {
            k: 1,
            head: HEAD.into(),
            pr: 2117,
            url: URL.into(),
            questions,
            decided,
        }
    }

    mod the_lines {
        use super::*;

        #[test]
        fn an_unsure_ruling_carries_its_question_and_its_tagged_choices() {
            let said = "I weighed it.\nFACTORY-QUESTION: f3: Is the rollback restriction acceptable?\nFACTORY-CHOICE: f3 settle: The documented restriction is accepted.\nFACTORY-CHOICE: f3 fix: Add a guard that refuses the rollback.\nFACTORY-RULING: f3 unsure: a product decision";
            assert_eq!(
                questions(said, &[unsure("f3")]),
                [Question {
                    id: "f3".into(),
                    text: "Is the rollback restriction acceptable?".into(),
                    choices: vec![
                        settle("The documented restriction is accepted."),
                        fix("Add a guard that refuses the rollback."),
                    ],
                }]
            );
        }

        #[test]
        fn an_unsure_ruling_with_no_lines_gets_the_two_plain_choices() {
            let found = questions(
                "FACTORY-RULING: f1 unsure: cannot tell",
                &[unsure("f1"), unsure("f2")],
            );
            assert_eq!(
                found.iter().map(|q| q.id.as_str()).collect::<Vec<_>>(),
                ["f1", "f2"]
            );
            for question in &found {
                assert_eq!(
                    question.choices,
                    [
                        settle("No change is needed."),
                        fix("Send it back with an instruction."),
                    ]
                );
                assert_eq!(
                    question.text,
                    format!("Does finding {} need a change?", question.id)
                );
            }
        }

        #[test]
        fn a_question_with_one_usable_choice_keeps_its_words_and_gets_the_two_plain_choices() {
            for choices in [
                "FACTORY-CHOICE: f1 settle: Accept it.",
                "FACTORY-CHOICE: f1 settle: Accept it.\nFACTORY-CHOICE: f1 settle: Accept it.",
                "FACTORY-CHOICE: f1 settle: Accept it.\nFACTORY-CHOICE: f1 maybe: Wait.",
                "FACTORY-CHOICE: f1 settle: Accept it.\nFACTORY-CHOICE: f1 fix:   ",
                "FACTORY-CHOICE: f1 settle: Accept it.\nFACTORY-CHOICE: f2 fix: Change it.",
                "FACTORY-CHOICE: f1 settle: Accept it.\nFACTORY-CHOICE: f1 fix: <instruction>",
            ] {
                let said = format!("FACTORY-QUESTION: f1: Accept the stall?\n{choices}");
                let found = questions(&said, &[unsure("f1")]);
                assert_eq!(found[0].text, "Accept the stall?", "{choices}");
                assert_eq!(
                    found[0].choices,
                    [settle(NO_CHANGE), fix(SEND_BACK)],
                    "{choices}"
                );
            }
        }

        #[test]
        fn choices_past_the_fourth_are_dropped() {
            let lines: String = (1..=6)
                .map(|n| format!("FACTORY-CHOICE: f1 fix: Do step {n}.\n"))
                .collect();
            let found = questions(&lines, &[unsure("f1")]);
            assert_eq!(
                found[0].choices,
                [
                    fix("Do step 1."),
                    fix("Do step 2."),
                    fix("Do step 3."),
                    fix("Do step 4."),
                ]
            );
        }

        #[test]
        fn a_choice_is_cut_to_its_first_sentence_and_a_file_name_does_not_end_one() {
            let said = "FACTORY-CHOICE: f1 fix: Move it to edit_rules.rs and keep v1.2 working. Then tell the owner.\nFACTORY-CHOICE: f1 settle: Leave it! Nobody minds.";
            let found = questions(said, &[unsure("f1")]);
            assert_eq!(
                found[0].choices,
                [
                    fix("Move it to edit_rules.rs and keep v1.2 working."),
                    settle("Leave it!"),
                ]
            );
        }

        #[test]
        fn a_long_text_is_cut_at_the_limit() {
            let long = "x".repeat(TEXT_LIMIT + 50);
            let said = format!(
                "FACTORY-QUESTION: f1: {long}\nFACTORY-CHOICE: f1 fix: {long}\nFACTORY-CHOICE: f1 settle: Leave it."
            );
            let found = questions(&said, &[unsure("f1")]);
            assert_eq!(found[0].text.chars().count(), TEXT_LIMIT);
            assert_eq!(found[0].choices[0].text.chars().count(), TEXT_LIMIT);
        }

        #[test]
        fn a_second_question_for_an_id_is_ignored_and_a_certain_ruling_has_none() {
            let said = "FACTORY-QUESTION: f1: The first?\nFACTORY-QUESTION: f1: The second?\nFACTORY-QUESTION: f2: Why?\nFACTORY-QUESTION: f9: Who?";
            let found = questions(
                said,
                &[
                    unsure("f1"),
                    ruling("f2", Verdict::Stands, "real"),
                    ruling("f3", Verdict::Wrong, "not real"),
                ],
            );
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].text, "The first?");
        }

        #[test]
        fn completing_keeps_a_whole_question_and_mends_a_missing_or_thin_one() {
            let whole = question("f1", vec![settle("Keep it."), fix("Drop it.")]);
            let thin = question("f2", vec![settle("Keep it.")]);
            let stray = question("f9", vec![settle("Keep it."), fix("Drop it.")]);
            let found = complete(
                vec![whole.clone(), thin, stray],
                &[
                    unsure("f1"),
                    unsure("f2"),
                    unsure("f3"),
                    ruling("f4", Verdict::Wrong, "no"),
                ],
            );
            assert_eq!(found[0], whole);
            assert_eq!(found[1].text, "What should happen to f2?");
            assert_eq!(found[1].choices, [settle(NO_CHANGE), fix(SEND_BACK)]);
            assert_eq!(found[2].text, "Does finding f3 need a change?");
            assert_eq!(found.len(), 3);
        }
    }

    mod the_marker {
        use super::*;

        #[test]
        fn it_names_the_issue_and_the_attempt() {
            assert_eq!(marker(&run()), "<!-- foundry-decision 2098-3 -->");
        }

        #[test]
        fn only_a_whole_marker_is_one() {
            assert!(is_marker(&marker(&run())));
            for other in [
                "",
                "<!-- softfac -->",
                "<!-- foundry-decision -->",
                "<!-- foundry-decision 2098 -->",
                "<!-- foundry-decision 2098-x -->",
                "<!-- foundry-decision 2098-3",
                "<!-- foundry-decisions 2098-3 -->",
            ] {
                assert!(!is_marker(other), "{other}");
            }
        }
    }

    mod the_comment {
        use super::*;

        fn one() -> Asked {
            asked(
                vec![question(
                    "f3",
                    vec![settle("The restriction is accepted."), fix("Add a guard.")],
                )],
                vec![
                    Decided {
                        id: "f1".into(),
                        stands: true,
                        reason: "the cap is real".into(),
                    },
                    Decided {
                        id: "f2".into(),
                        stands: false,
                        reason: "it does not apply".into(),
                    },
                ],
            )
        }

        #[test]
        fn it_opens_with_the_question_and_gives_a_line_to_paste_for_each_choice() {
            let body = comment(&one(), &[]);
            assert!(body.starts_with("What should happen to f3?\n"), "{body}");
            for part in [
                "\n- The restriction is accepted.\n",
                "\n- Add a guard.\n",
                "\nsettle f3: The restriction is accepted.\n",
                "\nfix f3: Add a guard.\n",
                URL,
                "does not edit the issue",
                "`factory:ready`",
            ] {
                assert!(body.contains(part), "{part:?} in {body}");
            }
        }

        #[test]
        fn it_shows_the_certain_rulings_as_decided_and_gives_no_line_for_them() {
            let body = comment(&one(), &[]);
            assert!(body.contains("- f1 stands: the cap is real"), "{body}");
            assert!(body.contains("- f2 is waived: it does not apply"), "{body}");
            for line in ["settle f1", "fix f1", "settle f2", "fix f2"] {
                assert!(!body.contains(line), "{line} in {body}");
            }
        }

        #[test]
        fn the_plain_send_back_choice_leaves_the_instruction_to_the_person() {
            let body = comment(
                &asked(
                    vec![question("f3", vec![settle(NO_CHANGE), fix(SEND_BACK)])],
                    vec![],
                ),
                &[],
            );
            assert!(
                body.contains("\nsettle f3: No change is needed.\n"),
                "{body}"
            );
            assert!(body.contains("\nfix f3: <instruction>\n"), "{body}");
            assert!(body.contains("Replace `<instruction>`"), "{body}");
            assert!(!comment(&one(), &[]).contains("<instruction>"));
        }

        #[test]
        fn it_asks_each_question_and_adds_the_notes() {
            let choices = || vec![settle("Keep it."), fix("Drop it.")];
            let body = comment(
                &asked(
                    vec![question("f3", choices()), question("f4", choices())],
                    vec![],
                ),
                &["Machine: w1".into()],
            );
            assert!(body.contains("What should happen to f4?"), "{body}");
            assert!(body.contains("\nfix f4: Drop it.\n"), "{body}");
            assert!(body.contains("one line for each question"), "{body}");
            assert!(body.contains("\n\nMachine: w1\n\n"), "{body}");
        }

        #[test]
        fn a_directors_text_pings_no_one_and_forges_no_marker() {
            let mut asked = one();
            asked.questions[0].text = "Ask @tom <!-- foundry-decision 1-1 -->".into();
            asked.questions[0].choices[0].text = "Ask @tom <!-- softfac -->".into();
            asked.decided[0].reason = "Ask @tom <!-- softfac -->".into();
            let body = comment(&asked, &[]);
            assert!(!body.contains("<!--"), "{body}");
            assert!(!body.starts_with("Ask @tom"), "{body}");
            assert!(!body.contains("- Ask @tom"), "{body}");
        }

        #[test]
        fn the_pointer_names_the_open_question_and_links_the_pull_request() {
            let one = one();
            let body = pointer(&one, &open(&one.questions, &[]));
            assert!(body.contains("- f3: What should happen to f3?"), "{body}");
            assert!(body.contains(URL), "{body}");
            assert!(body.contains("`factory:ready`"), "{body}");
        }
    }

    mod the_answers {
        use super::*;

        fn two() -> Vec<Question> {
            let choices = || vec![settle("Keep it."), fix("Drop it.")];
            vec![question("f1", choices()), question("f2", choices())]
        }

        fn answer(id: &str, kind: ChoiceKind, text: &str, by: &str) -> Answer {
            Answer {
                id: id.into(),
                kind,
                text: text.into(),
                by: by.into(),
            }
        }

        #[test]
        fn a_line_for_every_question_answers_them_all() {
            let questions = two();
            let found = answers(
                &[
                    ("tom", "My call:\n\nsettle f1: Keep it.\n"),
                    ("ann", "  FIX  f2 : Drop it.\r\n"),
                ],
                &questions,
            );
            assert_eq!(
                found,
                [
                    answer("f1", ChoiceKind::Settle, "Keep it.", "tom"),
                    answer("f2", ChoiceKind::Fix, "Drop it.", "ann"),
                ]
            );
            assert!(open(&questions, &found).is_empty());
        }

        #[test]
        fn a_question_with_no_line_stays_open() {
            let questions = two();
            let found = answers(&[("tom", "fix f2: Drop it.")], &questions);
            assert_eq!(
                open(&questions, &found)
                    .iter()
                    .map(|q| q.id.as_str())
                    .collect::<Vec<_>>(),
                ["f1"]
            );
        }

        #[test]
        fn the_newest_line_for_a_question_wins() {
            let found = answers(
                &[
                    ("tom", "settle f1: Keep it.\nsettle f1: Keep it, really."),
                    ("ann", "fix f1: Drop it."),
                ],
                &two(),
            );
            assert_eq!(found, [answer("f1", ChoiceKind::Fix, "Drop it.", "ann")]);
        }

        #[test]
        fn what_is_not_a_whole_answer_line_is_none() {
            for line in [
                "settle f1:",
                "settle f1:   ",
                "settle f1 keep it",
                "settle: keep it",
                "settlef1: keep it",
                "> settle f1: Keep it.",
                "I would settle f1: Keep it.",
                "fix f3: Not asked.",
                "fix f1: <instruction>",
                "settle f1: <reason>",
                "stands f1: Keep it.",
                "fix f1 f2: Both.",
            ] {
                assert_eq!(answers(&[("tom", line)], &two()), [], "{line}");
            }
        }

        #[test]
        fn a_long_instruction_is_kept_to_its_limit() {
            let line = format!("fix f1: {}", "x".repeat(ANSWER_LIMIT + 9));
            let found = answers(&[("tom", &line)], &two());
            assert_eq!(found[0].text.chars().count(), ANSWER_LIMIT);
        }
    }

    mod the_recorded_cases {
        use super::super::super::arbiter::rulings;
        use super::*;

        struct Case {
            said: &'static str,
            disputed: &'static [&'static str],
            asked: &'static str,
        }

        const CASES: [Case; 4] = [
            Case {
                said: "FACTORY-RULING: f3 unsure: the rollback hazard is real and only documented, but no guard can be built in this change and the cause is the `person@foundry` login that issue criterion 4 fixes, so accepting the restriction or changing the issue is a person's product decision.",
                disputed: &["f3"],
                asked: "f3",
            },
            Case {
                said: "FACTORY-RULING: f11 unsure: the stall after a rollback is real, but it comes from the older release's deliberate never-skip rule, which this branch cannot change; whether to accept the documented manual recovery or first ship a release that skips unreadable own rows is a release-order decision for a person.",
                disputed: &["f11"],
                asked: "f11",
            },
            Case {
                said: "FACTORY-RULING: f1 stands: with the detail before the command, any detail over about 10 characters pushed the 290-character reason past the 300-character cap and cut the install command; the head fixes it by putting the detail after the command.\nFACTORY-RULING: f2 unsure: the command does fail when ~/rawphp-skills already exists, but issue criterion 1 and the approved spec's OP2 pin this exact literal, and the reviewer's first suggested form would exceed the 300-character reason cap, so changing it is a decision for the spec's owner.",
                disputed: &["f1", "f2"],
                asked: "f2",
            },
            Case {
                said: "FACTORY-RULING: f6 unsure: The premise is true and AGENTS.md's rule applies: #2041 does not name edit_rules.rs. But the two rules are the only fix for f4 and f1, because rename runs on the local machine's copy and only the acting coordinator can refuse a stale edit, so removing them reopens both. Widening #2041 or splitting to a follow-up is the issue owner's call; project_removed also refuses an add retried under a removed id, and I could not check whether another open issue edits host_refusal.",
                disputed: &["f6"],
                asked: "f6",
            },
        ];

        #[test]
        fn each_gives_a_question_whose_pasted_lines_answer_it() {
            for case in CASES {
                let disputed: Vec<String> = case.disputed.iter().map(|id| (*id).into()).collect();
                let ruled = rulings(case.said, &disputed);
                let questions = questions(case.said, &ruled);
                assert_eq!(questions.len(), 1, "{}", case.asked);
                assert_eq!(questions[0].id, case.asked);
                assert_eq!(questions[0].choices.len(), 2);
                assert_eq!(decided(&ruled).len(), disputed.len() - 1);
                let body = comment(&asked(questions.clone(), decided(&ruled)), &[]);
                for kind in ["settle", "fix"] {
                    let line = body
                        .lines()
                        .find(|line| line.starts_with(&format!("{kind} {}: ", case.asked)))
                        .unwrap()
                        .replace("<instruction>", "Widen the change.");
                    let found = answers(&[("tom", &line)], &questions);
                    assert_eq!(found[0].kind.word(), kind);
                    assert!(open(&questions, &found).is_empty());
                }
            }
        }
    }

    #[test]
    fn a_stored_question_reads_back() {
        let stored = asked(
            vec![question("f1", vec![settle("Keep it."), fix("Drop it.")])],
            vec![],
        );
        let json = serde_json::to_string(&stored).unwrap();
        assert!(!json.contains("decided"), "{json}");
        assert_eq!(serde_json::from_str::<Asked>(&json).unwrap(), stored);
    }
}
