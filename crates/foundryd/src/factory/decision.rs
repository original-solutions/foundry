use super::arbiter::{Finding, Ruling, SETTLE, Verdict, for_github, last_line, names};
use super::text::{code_block, digits, reason_line, sanitize};
use foundry_proto::factory::{AnswerKind, GivenAnswer, IssueKey, RunId};
use serde::{Deserialize, Serialize};

pub const QUESTION_LINE: &str = "FACTORY-QUESTION: ";
pub const CHOICE_LINE: &str = "FACTORY-CHOICE: ";
pub const TEXT_LIMIT: usize = 300;
pub const ANSWER_LIMIT: usize = 4_000;
pub const OBJECTION_LIMIT: usize = 1_500;
pub const REPORT_LIMIT: usize = 8_000;
pub const FEWEST_CHOICES: usize = 2;
pub const MOST_CHOICES: usize = 4;
pub const NO_CHANGE: &str = "No change is needed.";
pub const SEND_BACK: &str = "Send it back with an instruction.";
pub const MARKER_PREFIX: &str = "<!-- foundry-decision";
const POINTER: &str =
    "`factory:ready` started no run, because the Director is still waiting for an answer:";
pub const NOT_EDITED: &str =
    "Answering does not edit the issue: to change what the issue asks for, edit the issue.";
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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    pub k: u32,
    pub head: String,
    pub pr: u64,
    pub url: String,
    pub questions: Vec<Question>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decided: Vec<Decided>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub about: Vec<About>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub report: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct About {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub site: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub objection: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub council: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub id: String,
    pub kind: ChoiceKind,
    pub text: String,
    pub by: String,
}

impl From<AnswerKind> for ChoiceKind {
    fn from(kind: AnswerKind) -> Self {
        match kind {
            AnswerKind::Settle => Self::Settle,
            AnswerKind::Fix => Self::Fix,
        }
    }
}

pub fn speaks(last_message: &str) -> bool {
    last_message
        .lines()
        .any(|line| line.starts_with(QUESTION_LINE) || line.starts_with(CHOICE_LINE))
}

fn clean(text: &str) -> String {
    sanitize(text, false).trim().to_string()
}

fn first_sentence(text: &str) -> &str {
    for (at, mark) in text.char_indices() {
        if !matches!(mark, '.' | '!' | '?') {
            continue;
        }
        let end = at + mark.len_utf8();
        let rest = &text[end..];
        let next = rest.trim_start();
        if next.len() < rest.len() && next.starts_with(char::is_uppercase) {
            return &text[..end];
        }
    }
    text
}

fn is_blank(text: &str) -> bool {
    text.is_empty() || [INSTRUCTION, REASON, "<one sentence>", "<question>"].contains(&text)
}

fn plain_choices() -> Vec<Choice> {
    vec![
        Choice::new(ChoiceKind::Settle, NO_CHANGE),
        Choice::new(ChoiceKind::Fix, SEND_BACK),
    ]
}

fn usable(choices: impl IntoIterator<Item = Choice>) -> Vec<Choice> {
    let mut kept: Vec<Choice> = Vec::new();
    for choice in choices {
        let choice = Choice::new(
            choice.kind,
            &reason_line(first_sentence(&clean(&choice.text)), TEXT_LIMIT),
        );
        if !is_blank(&choice.text) && !kept.contains(&choice) && kept.len() < MOST_CHOICES {
            kept.push(choice);
        }
    }
    if kept.len() < FEWEST_CHOICES {
        plain_choices()
    } else {
        kept
    }
}

pub fn questions(last_message: &str, rulings: &[Ruling]) -> Vec<Question> {
    let mut found: Vec<Question> = Vec::new();
    let mut choices: Vec<(&str, Choice)> = Vec::new();
    for line in last_message.lines() {
        if let Some((id, text)) = line
            .strip_prefix(QUESTION_LINE)
            .and_then(|rest| rest.split_once(':'))
        {
            if !found.iter().any(|question| question.id == id) {
                found.push(Question {
                    id: id.into(),
                    text: text.into(),
                    choices: Vec::new(),
                });
            }
        } else if let Some((head, text)) = line
            .strip_prefix(CHOICE_LINE)
            .and_then(|rest| rest.split_once(':'))
            && let Some((id, word)) = head.split_once(' ')
            && let Some(kind) = ChoiceKind::from_word(word.trim())
        {
            choices.push((id, Choice::new(kind, text)));
        }
    }
    for ruling in rulings {
        let mine: Vec<Choice> = choices
            .iter()
            .filter(|(id, _)| *id == ruling.id)
            .map(|(_, choice)| choice.clone())
            .collect();
        match found.iter_mut().find(|question| question.id == ruling.id) {
            Some(question) => question.choices = mine,
            None => found.push(Question {
                id: ruling.id.clone(),
                text: String::new(),
                choices: mine,
            }),
        }
    }
    complete(found, rulings)
}

pub fn complete(asked: Vec<Question>, rulings: &[Ruling]) -> Vec<Question> {
    rulings
        .iter()
        .filter(|ruling| ruling.verdict == Verdict::Unsure)
        .map(|ruling| {
            let (text, choices) = asked
                .iter()
                .find(|question| question.id == ruling.id)
                .map(|question| {
                    (
                        reason_line(&question.text, TEXT_LIMIT),
                        question.choices.clone(),
                    )
                })
                .unwrap_or_default();
            Question {
                id: ruling.id.clone(),
                text: if is_blank(&text) {
                    format!("Does finding {} need a change?", ruling.id)
                } else {
                    text
                },
                choices: usable(choices),
            }
        })
        .collect()
}

pub fn decided(rulings: &[Ruling]) -> Vec<Decided> {
    rulings
        .iter()
        .filter(|ruling| ruling.verdict != Verdict::Unsure)
        .map(|ruling| Decided {
            id: ruling.id.clone(),
            stands: ruling.verdict == Verdict::Stands,
            reason: ruling.reason.clone(),
        })
        .collect()
}

pub fn about(rulings: &[Ruling], findings: &[String], said: &str) -> Vec<About> {
    let findings: Vec<Finding> = findings
        .iter()
        .filter_map(|line| Finding::parse(line))
        .collect();
    let ids: Vec<&str> = rulings.iter().map(|ruling| ruling.id.as_str()).collect();
    rulings
        .iter()
        .filter(|ruling| ruling.verdict == Verdict::Unsure)
        .map(|ruling| {
            let found = findings.iter().find(|finding| finding.id == ruling.id);
            About {
                id: ruling.id.clone(),
                site: found
                    .map(|finding| finding.site.clone())
                    .unwrap_or_default(),
                title: found
                    .map(|finding| finding.title.clone())
                    .unwrap_or_default(),
                reasoning: ruling.reason.clone(),
                objection: objection(said, &ruling.id, &ids),
                council: String::new(),
            }
        })
        .collect()
}

pub fn objection(said: &str, id: &str, ids: &[&str]) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut mine = false;
    for line in said.lines() {
        if names(line, id) {
            mine = true;
        } else if line.trim().is_empty()
            || line.starts_with("FACTORY-")
            || ids.iter().any(|other| names(line, other))
        {
            mine = false;
        }
        if mine && !line.starts_with("FACTORY-") {
            kept.push(line.trim_end());
        }
    }
    kept.join("\n").chars().take(OBJECTION_LIMIT).collect()
}

pub fn report(said: &str) -> String {
    said.trim().chars().take(REPORT_LIMIT).collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    NotAsked(String),
    Missing(Vec<String>),
    NoText(String),
    TooLong(String),
}

pub fn accept(given: &[GivenAnswer], questions: &[Question]) -> Result<Vec<GivenAnswer>, Refused> {
    if let Some(stray) = given.iter().find(|answer| {
        !questions.iter().any(|question| question.id == answer.id)
            || given.iter().filter(|other| other.id == answer.id).count() > 1
    }) {
        return Err(Refused::NotAsked(clean(&stray.id)));
    }
    let missing: Vec<String> = questions
        .iter()
        .filter(|question| !given.iter().any(|answer| answer.id == question.id))
        .map(|question| question.id.clone())
        .collect();
    if !missing.is_empty() {
        return Err(Refused::Missing(missing));
    }
    questions
        .iter()
        .filter_map(|question| given.iter().find(|answer| answer.id == question.id))
        .map(|answer| {
            let text = clean(&answer.text);
            if is_blank(&text) || (answer.kind == AnswerKind::Fix && text == SEND_BACK) {
                return Err(Refused::NoText(answer.id.clone()));
            }
            if text.chars().count() > ANSWER_LIMIT {
                return Err(Refused::TooLong(answer.id.clone()));
            }
            Ok(GivenAnswer {
                id: answer.id.clone(),
                kind: answer.kind,
                text,
            })
        })
        .collect()
}

pub fn answered_comment(run: &RunId, answers: &[GivenAnswer]) -> String {
    format!(
        "A person answered the Director's question on the Foundry board.\n\n{}\n\n{NOT_EDITED}\n\n{}",
        answered_lines(answers),
        marker(run)
    )
}

pub fn answered_lines(answers: &[GivenAnswer]) -> String {
    let lines: Vec<String> = answers.iter().map(answered_line).collect();
    lines.join("\n")
}

fn answered_line(answer: &GivenAnswer) -> String {
    let (id, text) = (for_github(&answer.id), for_github(&answer.text));
    match answer.kind {
        AnswerKind::Settle => format!("{SETTLE}{id}: {text}"),
        AnswerKind::Fix => format!("{} {id}: {text}", ChoiceKind::Fix.word()),
    }
}

pub fn is_answered_comment(run: &RunId, body: &str) -> bool {
    last_line(body) == Some(marker(run).as_str())
}

pub fn is_answered_with(body: &str, lines: &str) -> bool {
    lines
        .lines()
        .all(|line| body.lines().any(|said| said.trim_end() == line.trim_end()))
}

pub fn lines_to_paste(question: &Question) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let others = [
        format!("{} {}: {REASON}", ChoiceKind::Settle.word(), question.id),
        format!("{} {}: {INSTRUCTION}", ChoiceKind::Fix.word(), question.id),
    ];
    for line in question
        .choices
        .iter()
        .map(|choice| paste_line(&question.id, choice))
        .chain(others)
    {
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    lines
}

pub fn line_of(answer: &GivenAnswer) -> String {
    paste_line(
        &answer.id,
        &Choice {
            kind: answer.kind.into(),
            text: answer.text.clone(),
        },
    )
}

pub fn needs_text(choice: &Choice) -> bool {
    choice.kind == ChoiceKind::Fix && choice.text == SEND_BACK
}

pub fn marker(run: &RunId) -> String {
    format!("{MARKER_PREFIX} {}-{} -->", run.issue(), run.attempt())
}

pub fn is_marker(line: &str) -> bool {
    line.strip_prefix(MARKER_PREFIX)
        .and_then(|rest| rest.strip_prefix(' '))
        .and_then(|rest| rest.strip_suffix(" -->"))
        .and_then(|rest| rest.rsplit_once('-'))
        .is_some_and(|(issue, attempt)| {
            issue.parse::<IssueKey>().is_ok() && digits::<u32>(attempt).is_some()
        })
}

fn paste_line(id: &str, choice: &Choice) -> String {
    let text = if *choice == Choice::new(ChoiceKind::Fix, SEND_BACK) {
        INSTRUCTION.to_string()
    } else {
        sanitize(&choice.text, false).replace("<!--", "< !--")
    };
    format!("{} {}: {text}", choice.kind.word(), sanitize(id, false))
}

fn asks(question: &Question, council: &str) -> String {
    let choices: Vec<String> = question
        .choices
        .iter()
        .map(|choice| format!("- {}", for_github(&choice.text)))
        .collect();
    let lines: Vec<String> = question
        .choices
        .iter()
        .map(|choice| code_block(&paste_line(&question.id, choice)))
        .collect();
    let council: Vec<String> = council.lines().map(for_github).collect();
    let council = if council.is_empty() {
        String::new()
    } else {
        format!("{}\n\n", council.join("\n"))
    };
    format!(
        "{}\n\n{council}The choices for finding {}:\n\n{}\n\nTo answer, paste one of these lines in a comment on the pull request:\n\n{}",
        for_github(&question.text),
        for_github(&question.id),
        choices.join("\n"),
        lines.join("\n\n")
    )
}

pub fn comment(asked: &Asked, notes: &[String]) -> String {
    let mut parts: Vec<String> = asked
        .questions
        .iter()
        .map(|question| {
            let council = asked
                .about
                .iter()
                .find(|about| about.id == question.id)
                .map_or("", |about| about.council.as_str());
            asks(question, council)
        })
        .collect();
    let mut how = format!(
        "The pull request to answer on: {}\n\n",
        for_github(&asked.url)
    );
    if asked.questions.len() > 1 {
        how.push_str("Paste one line for each question. ");
    }
    if parts.iter().any(|part| part.contains(INSTRUCTION)) {
        how.push_str(&format!(
            "Replace `{INSTRUCTION}` with what the next build session must do. "
        ));
    }
    how.push_str("You can change the words after the colon, on one line. Only an instructor's comment answers. Then set the label back to `factory:ready`. ");
    how.push_str(NOT_EDITED);
    parts.push(how);
    if !asked.decided.is_empty() {
        let lines: Vec<String> = asked
            .decided
            .iter()
            .map(|ruling| {
                format!(
                    "- {} {}: {}",
                    for_github(&ruling.id),
                    if ruling.stands { "stands" } else { "is waived" },
                    for_github(&ruling.reason)
                )
            })
            .collect();
        parts.push(format!(
            "Already decided by the Director, and applied when you have answered:\n\n{}",
            lines.join("\n")
        ));
    }
    parts.extend(notes.iter().cloned());
    parts.join("\n\n")
}

pub fn is_pointer(body: &str) -> bool {
    body.starts_with(POINTER)
}

pub fn pointer(asked: &Asked, open: &[&Question]) -> String {
    let lines: Vec<String> = open
        .iter()
        .map(|question| {
            format!(
                "- {}: {}",
                for_github(&question.id),
                for_github(&question.text)
            )
        })
        .collect();
    format!(
        "{POINTER}\n\n{}\n\nAnswer in a comment on the pull request, {}, with a line from the Director's question above. Then set `factory:ready` again.",
        lines.join("\n"),
        for_github(&asked.url)
    )
}

fn answer_line(line: &str) -> Option<(ChoiceKind, &str, String)> {
    let (head, text) = line.trim().split_once(':')?;
    let (word, id) = head.split_once([' ', '\t'])?;
    let text = reason_line(text, ANSWER_LIMIT);
    (!is_blank(&text)).then_some((ChoiceKind::from_word(word)?, id.trim(), text))
}

pub fn answers(comments: &[(&str, &str)], questions: &[Question]) -> Vec<Answer> {
    let lines: Vec<(&str, ChoiceKind, &str, String)> = comments
        .iter()
        .flat_map(|(by, body)| body.lines().map(move |line| (*by, line)))
        .filter_map(|(by, line)| answer_line(line).map(|(kind, id, text)| (by, kind, id, text)))
        .collect();
    questions
        .iter()
        .filter_map(|question| {
            lines
                .iter()
                .rfind(|(_, _, id, _)| *id == question.id)
                .map(|(by, kind, _, text)| Answer {
                    id: question.id.clone(),
                    kind: *kind,
                    text: text.clone(),
                    by: (*by).to_string(),
                })
        })
        .collect()
}

pub fn open<'a>(questions: &'a [Question], answers: &[Answer]) -> Vec<&'a Question> {
    questions
        .iter()
        .filter(|question| !answers.iter().any(|answer| answer.id == question.id))
        .collect()
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub mod recorded {
    pub struct Case {
        pub said: &'static str,
        pub disputed: &'static [&'static str],
        pub asked: &'static str,
    }

    pub const CASES: [Case; 4] = [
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
}

#[cfg(test)]
#[cfg(not(macos_check))]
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
            ..Asked::default()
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
        fn it_names_a_prefixed_key_and_is_one() {
            let run = "acme__widgets__ISS-123__2".parse().unwrap();
            assert_eq!(marker(&run), "<!-- foundry-decision ISS-123-2 -->");
            assert!(is_marker(&marker(&run)));
            for other in [
                "<!-- foundry-decision ISS-123 -->",
                "<!-- foundry-decision iss-123-2 -->",
                "<!-- foundry-decision ISS-123-x -->",
                "<!-- foundry-decision 1-123-2 -->",
            ] {
                assert!(!is_marker(other), "{other}");
            }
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
            assert!(body.ends_with("\n\nMachine: w1"), "{body}");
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
        use super::super::recorded::CASES;
        use super::*;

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

    mod the_answers_from_foundry {
        use super::super::super::arbiter::rulings;
        use super::super::recorded::CASES;
        use super::*;

        fn given(id: &str, kind: AnswerKind, text: &str) -> GivenAnswer {
            GivenAnswer {
                id: id.into(),
                kind,
                text: text.into(),
            }
        }

        fn two() -> Vec<Question> {
            vec![
                question("f1", vec![settle("Keep it."), fix("Drop it.")]),
                question("f2", vec![settle("Fine."), fix(SEND_BACK)]),
            ]
        }

        #[test]
        fn one_for_every_question_is_taken_in_the_order_they_were_asked() {
            let taken = accept(
                &[
                    given("f2", AnswerKind::Fix, " Widen\nit. "),
                    given("f1", AnswerKind::Settle, "Keep it."),
                ],
                &two(),
            );
            assert_eq!(
                taken,
                Ok(vec![
                    given("f1", AnswerKind::Settle, "Keep it."),
                    given("f2", AnswerKind::Fix, "Widen it."),
                ])
            );
        }

        #[test]
        fn a_question_left_open_a_stray_id_and_a_second_answer_are_refused() {
            let one = given("f1", AnswerKind::Settle, "Keep it.");
            assert_eq!(
                accept(std::slice::from_ref(&one), &two()),
                Err(Refused::Missing(vec!["f2".into()]))
            );
            assert_eq!(
                accept(&[one.clone(), given("f9", AnswerKind::Fix, "x")], &two()),
                Err(Refused::NotAsked("f9".into()))
            );
            assert_eq!(
                accept(&[one.clone(), one], &two()),
                Err(Refused::NotAsked("f1".into()))
            );
        }

        #[test]
        fn an_answer_with_no_words_of_its_own_or_too_many_is_refused() {
            let asked = [question("f1", vec![settle("Keep it."), fix("Drop it.")])];
            for text in ["", " \n ", SEND_BACK, "<instruction>"] {
                assert_eq!(
                    accept(&[given("f1", AnswerKind::Fix, text)], &asked),
                    Err(Refused::NoText("f1".into())),
                    "{text:?}"
                );
            }
            let most = "x".repeat(ANSWER_LIMIT);
            assert!(accept(&[given("f1", AnswerKind::Fix, &most)], &asked).is_ok());
            assert_eq!(
                accept(&[given("f1", AnswerKind::Fix, &format!("{most}x"))], &asked),
                Err(Refused::TooLong("f1".into()))
            );
        }

        #[test]
        fn the_comment_settles_instructs_says_the_issue_is_not_edited_and_ends_with_the_marker() {
            let body = answered_comment(
                &run(),
                &[
                    given("f1", AnswerKind::Settle, "Keep it."),
                    given("f2", AnswerKind::Fix, "Widen it."),
                ],
            );
            assert_eq!(
                body,
                "A person answered the Director's question on the Foundry board.\n\nsettle f1: Keep it.\nfix f2: Widen it.\n\nAnswering does not edit the issue: to change what the issue asks for, edit the issue.\n\n<!-- foundry-decision 2098-3 -->"
            );
            assert!(is_answered_comment(&run(), &body));
            let next = RunId::new("original-solutions/foundry", 2098, 4).unwrap();
            assert!(!is_answered_comment(&next, &body));
        }

        #[test]
        fn a_comment_answers_with_the_same_words_only_when_it_has_the_line_of_every_answer() {
            let first = given("f1", AnswerKind::Settle, "Keep it.");
            let second = given("f2", AnswerKind::Fix, "Widen it.");
            let both = [first.clone(), second.clone()];
            let body = answered_comment(&run(), &both);
            assert!(is_answered_with(&body, &answered_lines(&both)));
            assert!(is_answered_with(
                &body.replace('\n', "\r\n"),
                &answered_lines(&both)
            ));
            for other in [
                given("f2", AnswerKind::Settle, "Widen it."),
                given("f2", AnswerKind::Fix, "Widen"),
                given("f3", AnswerKind::Fix, "Widen it."),
            ] {
                assert!(!is_answered_with(
                    &body,
                    &answered_lines(&[first.clone(), other])
                ));
            }
            let less = answered_comment(&run(), &[first]);
            assert!(!is_answered_with(&less, &answered_lines(&both)));
        }

        #[test]
        fn a_comment_that_quotes_the_marker_and_goes_on_is_not_the_answer() {
            let body = answered_comment(&run(), &[given("f1", AnswerKind::Settle, "Keep it.")]);
            assert!(!is_answered_comment(
                &run(),
                &format!("{body}\n\nIs this right?")
            ));
        }

        #[test]
        fn an_answer_pings_no_one_and_forges_no_marker() {
            let body = answered_comment(
                &run(),
                &[given(
                    "f1",
                    AnswerKind::Fix,
                    "ask @tom <!-- foundry-decision 1-1 -->",
                )],
            );
            assert!(!body.contains("@tom"), "{body}");
            assert_eq!(body.matches("<!--").count(), 1, "{body}");
        }

        #[test]
        fn the_lines_to_paste_answer_the_question_with_each_choice_or_with_other_words() {
            assert_eq!(
                lines_to_paste(&two()[0]),
                [
                    "settle f1: Keep it.",
                    "fix f1: Drop it.",
                    "settle f1: <reason>",
                    "fix f1: <instruction>",
                ]
            );
            assert_eq!(
                lines_to_paste(&two()[1]),
                [
                    "settle f2: Fine.",
                    "fix f2: <instruction>",
                    "settle f2: <reason>",
                ]
            );
        }

        #[test]
        fn only_the_plain_send_back_choice_needs_words() {
            assert!(needs_text(&fix(SEND_BACK)));
            assert!(!needs_text(&fix("Drop it.")));
            assert!(!needs_text(&settle("Keep it.")));
        }

        #[test]
        fn a_question_is_shown_with_its_finding_the_reasoning_and_the_sessions_own_objection() {
            let ruled = [
                unsure("f1"),
                ruling("f2", Verdict::Stands, "it is wrong"),
                unsure("f11"),
            ];
            let findings = [
                [
                    "f1",
                    "issue",
                    "src/a.rs:4",
                    "The guard is missing",
                    "Add it",
                ]
                .join(" | "),
                ["f11", "issue", "src/b.rs:9", "The name lies", "Rename it"].join(" | "),
            ];
            let said = "I fixed the rest.\n\nf1: no guard can be built here,\nbecause the login comes later.\nf2: not mine\nf11: the name is the spec's.\n\nFACTORY-STOP: stuck";
            let shown = about(&ruled, &findings, said);
            assert_eq!(
                shown.iter().map(|one| one.id.as_str()).collect::<Vec<_>>(),
                ["f1", "f11"]
            );
            assert_eq!(
                shown[0].objection,
                "f1: no guard can be built here,\nbecause the login comes later."
            );
            assert_eq!(shown[1].objection, "f11: the name is the spec's.");
            assert_eq!(shown[0].reasoning, "it is a product decision");
            assert_eq!(
                (shown[0].site.as_str(), shown[0].title.as_str()),
                ("src/a.rs:4", "The guard is missing")
            );
            assert_eq!(
                about(&ruled[..1], &[], "nothing of it")[0],
                About {
                    id: "f1".into(),
                    reasoning: "it is a product decision".into(),
                    ..About::default()
                }
            );
        }

        #[test]
        fn a_report_is_kept_whole_up_to_its_limit() {
            assert_eq!(report("\n all of it \n"), "all of it");
            let long = "é".repeat(REPORT_LIMIT + 5);
            assert_eq!(report(&long).chars().count(), REPORT_LIMIT);
        }

        #[test]
        fn each_recorded_case_is_answered_by_each_of_its_buttons() {
            for case in CASES {
                let disputed: Vec<String> = case.disputed.iter().map(|id| (*id).into()).collect();
                let questions = questions(case.said, &rulings(case.said, &disputed));
                for choice in &questions[0].choices {
                    let kind = match choice.kind {
                        ChoiceKind::Settle => AnswerKind::Settle,
                        ChoiceKind::Fix => AnswerKind::Fix,
                    };
                    let text = if needs_text(choice) {
                        "Widen the change."
                    } else {
                        &choice.text
                    };
                    let taken = accept(&[given(case.asked, kind, text)], &questions).unwrap();
                    let line = line_of(&taken[0]);
                    let found = answers(&[("director", &line)], &questions);
                    assert_eq!(found[0].text, text, "{}", case.asked);
                    assert_eq!(found[0].kind, choice.kind);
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
