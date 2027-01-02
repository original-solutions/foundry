use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

pub type SkipTokenOrEmpty = String;

#[derive(Debug, Clone, Copy)]
pub struct Attempt<'a> {
    pub issue_body: &'a str,
    pub receipt: &'a str,
    pub blobs: &'a BTreeSet<String>,
    pub test_texts: &'a BTreeMap<String, SkipTokenOrEmpty>,
    pub not_executed: &'a BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Absent,
    Accepted,
    Rejected(Vec<Rejection>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejection {
    pub criterion: Option<String>,
    pub block: Option<String>,
    pub reason: Reason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    Missing,
    Duplicate,
    NotACriterion,
    Malformed(String),
    Failed(String),
    NotABlob(String),
    NoTestText(String),
    Ignored(String),
    NotExecuted(String),
}

impl Reason {
    pub fn is_about_form(&self) -> bool {
        match self {
            Reason::Missing
            | Reason::Duplicate
            | Reason::NotACriterion
            | Reason::Malformed(_)
            | Reason::NotABlob(_)
            | Reason::NoTestText(_)
            | Reason::Ignored(_) => true,
            Reason::Failed(_) | Reason::NotExecuted(_) => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NeedsPerson {
    pub criterion: String,
    pub what: String,
}

const HEADING: &str = "## Acceptance criteria";
const CHECKBOXES: [&str; 2] = ["- [ ]", "- [x]"];
const SKIP_TOKENS: [&str; 4] = ["#[ignore", "it.skip", "test.skip", "describe.skip"];
const FACTORY_DIR: &str = ".factory";
const NEEDS_A_PERSON: &str = "needs a person:";

pub fn criteria(issue_body: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut inside = false;
    let mut fence: Option<(char, usize)> = None;
    for line in issue_body.lines() {
        let line = line.trim_end();
        let marker = fence_marker(line);
        if let Some((open_mark, open_len)) = fence {
            if marker.is_some_and(|(mark, len, rest)| {
                mark == open_mark && len >= open_len && rest.is_empty()
            }) {
                fence = None;
            }
        } else if let Some((mark, len, _)) = marker {
            fence = Some((mark, len));
        } else if line == HEADING {
            inside = true;
        } else if heading_level(line).is_some_and(|level| level <= 2) {
            inside = false;
        } else if inside
            && let Some(text) = CHECKBOXES
                .iter()
                .find_map(|checkbox| line.strip_prefix(checkbox))
        {
            found.push(text.trim().to_string());
        }
    }
    found
}

fn fence_marker(line: &str) -> Option<(char, usize, &str)> {
    let line = line.trim_start();
    let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let len = line.chars().take_while(|c| *c == mark).count();
    (len >= 3).then(|| (mark, len, line[len..].trim()))
}

fn heading_level(line: &str) -> Option<usize> {
    let level = line.bytes().take_while(|b| *b == b'#').count();
    let rest = &line[level..];
    ((1..=6).contains(&level) && (rest.is_empty() || rest.starts_with([' ', '\t'])))
        .then_some(level)
}

pub fn check(attempt: &Attempt) -> Verdict {
    let mut wanted = criteria(attempt.issue_body);
    let mut seen = BTreeSet::new();
    wanted.retain(|criterion| seen.insert(criterion.clone()));
    if wanted.is_empty() {
        return Verdict::Absent;
    }
    let blocks = blocks(attempt.receipt, &wanted);
    let mut rejections = Vec::new();
    for criterion in &wanted {
        let matching: Vec<&Block> = blocks
            .iter()
            .filter(|block| block.criterion.as_deref() == Some(criterion.as_str()))
            .collect();
        match matching.split_first() {
            None => rejections.push(Rejection {
                criterion: Some(criterion.clone()),
                block: None,
                reason: Reason::Missing,
            }),
            Some((first, extras)) => {
                rejections.extend(first.rejections(attempt));
                rejections.extend(extras.iter().map(|extra| extra.reject(Reason::Duplicate)));
            }
        }
    }
    for block in &blocks {
        match &block.criterion {
            None => {
                rejections.push(block.reject(Reason::Malformed("no criterion line".to_string())))
            }
            Some(criterion) if !wanted.contains(criterion) => {
                rejections.push(block.reject(Reason::NotACriterion))
            }
            Some(_) => {}
        }
    }
    if rejections.is_empty() {
        Verdict::Accepted
    } else {
        Verdict::Rejected(rejections)
    }
}

pub fn needs_a_person(attempt: &Attempt) -> Vec<NeedsPerson> {
    if check(attempt) != Verdict::Accepted {
        return Vec::new();
    }
    let mut wanted = criteria(attempt.issue_body);
    let mut seen = BTreeSet::new();
    wanted.retain(|criterion| seen.insert(criterion.clone()));
    let blocks = blocks(attempt.receipt, &wanted);
    wanted
        .into_iter()
        .filter_map(|criterion| {
            let block = blocks
                .iter()
                .find(|block| block.criterion.as_deref() == Some(criterion.as_str()))?;
            let what = block.reason.as_deref()?.strip_prefix(NEEDS_A_PERSON)?;
            Some(NeedsPerson {
                what: what.trim().to_string(),
                criterion,
            })
        })
        .collect()
}

#[derive(Default)]
struct Block {
    text: String,
    criterion: Option<String>,
    tests: Vec<String>,
    implementations: Vec<String>,
    result: Option<String>,
    reason: Option<String>,
    problems: Vec<String>,
}

fn blocks(receipt: &str, wanted: &[String]) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut lines = Vec::new();
    for line in receipt.lines().chain([""]) {
        if !line.trim().is_empty() {
            lines.push(line.trim_end());
        } else if !lines.is_empty() {
            blocks.push(Block::parse(&lines, wanted));
            lines.clear();
        }
    }
    blocks
}

impl Block {
    fn parse(lines: &[&str], wanted: &[String]) -> Block {
        let mut block = Block {
            text: lines.join("\n"),
            ..Block::default()
        };
        let mut fields = lines;
        if let Some((first, rest)) = lines.split_first()
            && !lines.iter().any(|line| Block::is_criterion_line(line))
            && wanted.iter().any(|criterion| criterion == first.trim())
        {
            block.criterion = Some(first.trim().to_string());
            fields = rest;
        }
        for line in fields {
            let Some((key, value)) = line.split_once(':') else {
                block.problems.push("a line is not a field".to_string());
                continue;
            };
            let value = value.trim().to_string();
            match key.trim() {
                "criterion" => block.once("criterion", value, |b| &mut b.criterion),
                "test" => block.tests.push(value),
                "implementation" => block.implementations.push(value),
                "result" => block.once("result", value, |b| &mut b.result),
                "reason" => block.once("reason", value, |b| &mut b.reason),
                _ => block.problems.push("a field is not known".to_string()),
            }
        }
        block
    }

    fn is_criterion_line(line: &str) -> bool {
        line.split_once(':')
            .is_some_and(|(key, _)| key.trim() == "criterion")
    }

    fn once(&mut self, name: &str, value: String, field: fn(&mut Block) -> &mut Option<String>) {
        if field(self).is_some() {
            self.problems.push(format!("more than one {name} line"));
        } else {
            *field(self) = Some(value);
        }
    }

    fn reject(&self, reason: Reason) -> Rejection {
        Rejection {
            criterion: self.criterion.clone(),
            block: Some(self.text.clone()),
            reason,
        }
    }

    fn rejections(&self, attempt: &Attempt) -> Vec<Rejection> {
        let mut reasons: Vec<Reason> = self
            .problems
            .iter()
            .map(|problem| Reason::Malformed(problem.clone()))
            .collect();
        if self.tests.is_empty() {
            reasons.push(Reason::Malformed("no test line".to_string()));
        }
        if self.implementations.is_empty() {
            reasons.push(Reason::Malformed("no implementation line".to_string()));
        }
        match (self.result.as_deref(), self.reason.as_deref()) {
            (Some("pass"), _) => {}
            (Some("fail"), Some(reason)) if !reason.is_empty() => {
                reasons.push(Reason::Failed(reason.to_string()))
            }
            (Some("fail"), _) => {
                reasons.push(Reason::Malformed("result fail with no reason".to_string()))
            }
            (Some(_), _) => reasons.push(Reason::Malformed(
                "result is neither pass nor fail".to_string(),
            )),
            (None, _) => reasons.push(Reason::Malformed("no result line".to_string())),
        }
        for test in &self.tests {
            match verified_path(test) {
                Some(path) => reasons.extend(blob_reason(path, attempt)),
                None => reasons.extend(suite_test_reason(test, attempt)),
            }
        }
        for path in &self.implementations {
            reasons.extend(blob_reason(path, attempt));
        }
        reasons
            .into_iter()
            .map(|reason| self.reject(reason))
            .collect()
    }
}

fn verified_path(test: &str) -> Option<&str> {
    let rest = test.strip_prefix("verified")?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NamedPaths {
    pub paths: BTreeSet<String>,
    pub tests: BTreeSet<String>,
}

pub fn named_paths(receipt: &str) -> NamedPaths {
    let mut named = NamedPaths::default();
    for block in blocks(receipt, &[]) {
        for test in &block.tests {
            match verified_path(test) {
                Some(path) => {
                    if !path.is_empty() {
                        named.paths.insert(path.to_owned());
                    }
                }
                None => {
                    if !test.is_empty() {
                        named.paths.insert(test.clone());
                        named.tests.insert(test.clone());
                    }
                }
            }
        }
        for implementation in &block.implementations {
            if !implementation.is_empty() {
                named.paths.insert(implementation.clone());
            }
        }
    }
    named
}

pub fn not_executed(receipt: &str, output: &str) -> BTreeSet<String> {
    let unrun: Vec<&str> = output
        .lines()
        .filter(|line| {
            let line = line.to_lowercase();
            ["skipped", "ignored", "not run"]
                .iter()
                .any(|word| line.contains(word))
        })
        .collect();
    named_paths(receipt)
        .tests
        .into_iter()
        .filter(|test| unrun.iter().any(|line| names_path(line, test)))
        .collect()
}

fn names_path(line: &str, path: &str) -> bool {
    let joined = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/');
    line.match_indices(path).any(|(at, _)| {
        let before = line[..at].chars().next_back();
        let mut after = line[at + path.len()..].chars();
        let next = after.next();
        let continues = match next {
            Some('.') => after.next().is_some_and(char::is_alphanumeric),
            Some(c) => joined(c),
            None => false,
        };
        !before.is_some_and(joined) && !continues
    })
}

fn blob_reason(path: &str, attempt: &Attempt) -> Option<Reason> {
    if path.is_empty() {
        Some(Reason::Malformed("a path is empty".to_string()))
    } else if !attempt.blobs.contains(path) {
        Some(Reason::NotABlob(path.to_string()))
    } else {
        None
    }
}

fn suite_test_reason(path: &str, attempt: &Attempt) -> Option<Reason> {
    blob_reason(path, attempt).or_else(|| match attempt.test_texts.get(path) {
        None => Some(Reason::NoTestText(path.to_string())),
        Some(text) if skips(text) => Some(Reason::Ignored(path.to_string())),
        Some(_) if attempt.not_executed.contains(path) => {
            Some(Reason::NotExecuted(path.to_string()))
        }
        Some(_) => None,
    })
}

pub(crate) fn skip_token(text: &str) -> Option<&'static str> {
    text.lines().find_map(|line| {
        let line = line.trim_start();
        SKIP_TOKENS.into_iter().find(|token| {
            line.strip_prefix(token)
                .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
        })
    })
}

fn skips(text: &str) -> bool {
    skip_token(text).is_some()
}

pub fn read_only_session_wrote(started_at: &str, head: Option<&str>, status: &[String]) -> bool {
    head.is_some_and(|head| !head.eq_ignore_ascii_case(started_at))
        || status.iter().any(|path| !under_factory(path))
}

pub fn read_only_job_wrote(started_at: &str, head: &str, status: &[String]) -> bool {
    read_only_session_wrote(started_at, (!head.is_empty()).then_some(head), status)
}

fn under_factory(path: &str) -> bool {
    path.strip_prefix(FACTORY_DIR)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::*;

    const ISSUE: &str = "## Outcome\n\
        \n\
        Something.\n\
        \n\
        ## Acceptance criteria\n\
        \n\
        - [ ] The first thing works.\n\
        - [x] The second thing works.\n\
        \n\
        ## Notes\n\
        \n\
        - [ ] Not a criterion, it is under Notes.\n";

    const PASSING: &str = "criterion: The first thing works.\n\
        test: crates/a/src/first.rs\n\
        implementation: crates/a/src/lib.rs\n\
        result: pass\n\
        \n\
        criterion: The second thing works.\n\
        test: web/src/Second.test.tsx\n\
        implementation: web/src/Second.tsx\n\
        result: pass\n";

    struct Tree {
        blobs: BTreeSet<String>,
        test_texts: BTreeMap<String, String>,
        not_executed: BTreeSet<String>,
    }

    impl Tree {
        fn new() -> Tree {
            let mut tree = Tree {
                blobs: BTreeSet::new(),
                test_texts: BTreeMap::new(),
                not_executed: BTreeSet::new(),
            };
            tree.test("crates/a/src/first.rs", "#[test]\nfn first() {}\n");
            tree.test(
                "web/src/Second.test.tsx",
                "it('works', () => {\n  expect(1).toBe(1);\n});\n",
            );
            tree.blob("crates/a/src/lib.rs");
            tree.blob("web/src/Second.tsx");
            tree
        }

        fn blob(&mut self, path: &str) {
            self.blobs.insert(path.to_string());
        }

        fn test(&mut self, path: &str, text: &str) {
            self.blob(path);
            self.test_texts.insert(path.to_string(), text.to_string());
        }

        fn check(&self, issue_body: &str, receipt: &str) -> Verdict {
            check(&Attempt {
                issue_body,
                receipt,
                blobs: &self.blobs,
                test_texts: &self.test_texts,
                not_executed: &self.not_executed,
            })
        }
    }

    fn reasons(verdict: Verdict) -> Vec<(Option<String>, Reason)> {
        match verdict {
            Verdict::Rejected(rejections) => rejections
                .into_iter()
                .map(|r| (r.criterion, r.reason))
                .collect(),
            other => panic!("expected a rejection, got {other:?}"),
        }
    }

    fn first() -> Option<String> {
        Some("The first thing works.".to_string())
    }

    fn second() -> Option<String> {
        Some("The second thing works.".to_string())
    }

    mod criteria_lines {
        use super::*;

        #[test]
        fn criteria_are_the_checkbox_lines_under_the_heading_trimmed() {
            assert_eq!(
                criteria(ISSUE),
                vec!["The first thing works.", "The second thing works."]
            );
        }

        #[test]
        fn the_heading_match_is_case_sensitive() {
            let body = "## Acceptance Criteria\n\n- [ ] A thing.\n";
            assert!(criteria(body).is_empty());
            let body = "## acceptance criteria\n\n- [ ] A thing.\n";
            assert!(criteria(body).is_empty());
        }

        #[test]
        fn a_nested_line_is_not_a_criterion() {
            let body = "## Acceptance criteria\n\n- [ ] Top.\n  - [ ] Nested.\n\t- [x] Tabbed.\n";
            assert_eq!(criteria(body), vec!["Top."]);
        }

        #[test]
        fn only_lines_starting_with_a_checkbox_count() {
            let body = "## Acceptance criteria\n\nIntro text.\n- plain bullet\n* [ ] star\n- [X] capital\n- [ ]   Spaced.  \n";
            assert_eq!(criteria(body), vec!["Spaced."]);
        }

        #[test]
        fn the_section_ends_at_the_next_heading_of_the_same_or_higher_level() {
            let body = "## Acceptance criteria\n- [ ] A.\n### Detail\n- [ ] B.\n# Top\n- [ ] C.\n";
            assert_eq!(criteria(body), vec!["A.", "B."]);
        }

        #[test]
        fn a_line_that_starts_with_a_hash_but_is_not_a_heading_does_not_end_the_section() {
            let body = "## Acceptance criteria\n- [ ] A.\n#959 lands first\n- [ ] B.\n";
            assert_eq!(criteria(body), vec!["A.", "B."]);
        }

        #[test]
        fn a_line_inside_a_code_fence_is_neither_a_heading_nor_a_criterion() {
            let body = "## Acceptance criteria\n\
                - [ ] A.\n\
                `` `x` `` is inline code.\n\
                - [ ] A2.\n\
                ```sh\n\
                # run the migration\n\
                ```text\n\
                - [ ] Fenced.\n\
                ```\n\
                - [ ] B.\n\
                ~~~~\n\
                ````\n\
                ## Notes\n\
                ~~~\n\
                ~~~~~\n\
                - [x] C.\n\
                ## Notes\n\
                - [ ] D.\n";
            assert_eq!(criteria(body), vec!["A.", "A2.", "B.", "C."]);
        }

        #[test]
        fn a_heading_inside_a_code_fence_does_not_start_the_section() {
            let body = "```md\n## Acceptance criteria\n- [ ] Example.\n```\n- [ ] After.\n";
            assert!(criteria(body).is_empty());
        }

        #[test]
        fn a_repeated_criterion_line_needs_one_block() {
            let body = "## Acceptance criteria\n- [ ] The first thing works.\n- [x] The first thing works.\n";
            let receipt = PASSING.split("\n\n").next().unwrap();
            assert_eq!(Tree::new().check(body, receipt), Verdict::Accepted);
            let failing = receipt.replace("result: pass", "result: fail\nreason: no");
            assert_eq!(
                reasons(Tree::new().check(body, &failing)),
                vec![(first(), Reason::Failed("no".to_string()))]
            );
        }

        #[test]
        fn crlf_line_endings_read_the_same() {
            let body = "## Acceptance criteria\r\n\r\n- [ ] A.\r\n- [x] B.\r\n";
            assert_eq!(criteria(body), vec!["A.", "B."]);
        }

        #[test]
        fn no_heading_is_absent() {
            let tree = Tree::new();
            assert_eq!(
                tree.check("## Outcome\n\n- [ ] A.\n", PASSING),
                Verdict::Absent
            );
        }

        #[test]
        fn a_heading_with_no_criterion_lines_is_absent() {
            let tree = Tree::new();
            assert_eq!(
                tree.check(
                    "## Acceptance criteria\n\nNone yet.\n  - [ ] nested\n",
                    PASSING
                ),
                Verdict::Absent
            );
        }
    }

    mod receipt_blocks {
        use super::*;

        #[test]
        fn every_criterion_with_one_passing_block_and_blob_paths_is_accepted() {
            assert_eq!(Tree::new().check(ISSUE, PASSING), Verdict::Accepted);
        }

        #[test]
        fn a_passing_block_that_names_what_could_not_be_seen_is_accepted() {
            let mut tree = Tree::new();
            tree.blob(".github/workflows/check.yml");
            let receipt = "criterion: The first thing works.\n\
                test: verified .github/workflows/check.yml\n\
                implementation: crates/a/src/lib.rs\n\
                result: pass\n\
                reason: not seen here: whether CI passes\n\
                \n\
                criterion: The second thing works.\n\
                test: web/src/Second.test.tsx\n\
                implementation: web/src/Second.tsx\n\
                result: pass\n";
            assert_eq!(tree.check(ISSUE, receipt), Verdict::Accepted);
        }

        #[test]
        fn criterion_text_matches_after_trim_and_blank_lines_may_hold_spaces() {
            let receipt = "\n\ncriterion:    The first thing works.   \n\
                test: crates/a/src/first.rs\n\
                implementation: crates/a/src/lib.rs\n\
                result: pass\n   \n\
                criterion: The second thing works.\r\n\
                test: web/src/Second.test.tsx\r\n\
                implementation: web/src/Second.tsx\r\n\
                result: pass\r\n\n\n";
            assert_eq!(Tree::new().check(ISSUE, receipt), Verdict::Accepted);
        }

        #[test]
        fn a_block_may_repeat_test_and_implementation() {
            let mut tree = Tree::new();
            tree.test("crates/a/tests/more.rs", "#[test]\nfn more() {}\n");
            tree.blob("crates/a/src/other.rs");
            let receipt = PASSING.replace(
                "implementation: crates/a/src/lib.rs\n",
                "implementation: crates/a/src/lib.rs\ntest: crates/a/tests/more.rs\nimplementation: crates/a/src/other.rs\n",
            );
            assert_eq!(tree.check(ISSUE, &receipt), Verdict::Accepted);
        }

        #[test]
        fn a_missing_criterion_is_rejected() {
            let receipt = PASSING.split("\n\n").next().unwrap();
            assert_eq!(
                reasons(Tree::new().check(ISSUE, receipt)),
                vec![(second(), Reason::Missing)]
            );
        }

        #[test]
        fn an_empty_receipt_rejects_every_criterion() {
            assert_eq!(
                reasons(Tree::new().check(ISSUE, "")),
                vec![(first(), Reason::Missing), (second(), Reason::Missing)]
            );
        }

        #[test]
        fn two_blocks_for_one_criterion_are_rejected() {
            let block = PASSING.split("\n\n").next().unwrap();
            let receipt = format!("{PASSING}\n{block}\n");
            assert_eq!(
                reasons(Tree::new().check(ISSUE, &receipt)),
                vec![(first(), Reason::Duplicate)]
            );
        }

        #[test]
        fn every_block_after_the_first_for_one_criterion_is_a_duplicate() {
            let block = PASSING.split("\n\n").next().unwrap();
            let receipt = format!("{PASSING}\n{block}\n\n{block}\n");
            assert_eq!(
                reasons(Tree::new().check(ISSUE, &receipt)),
                vec![(first(), Reason::Duplicate), (first(), Reason::Duplicate)]
            );
        }

        #[test]
        fn the_first_of_duplicate_blocks_is_still_checked() {
            let block = PASSING.split("\n\n").next().unwrap();
            let failing = block
                .replace("result: pass", "result: fail\nreason: no")
                .replace("crates/a/src/lib.rs", "crates/a/src/gone.rs");
            let receipt = PASSING.replacen(block, &format!("{failing}\n\n{block}"), 1);
            assert_eq!(
                reasons(Tree::new().check(ISSUE, &receipt)),
                vec![
                    (first(), Reason::Failed("no".to_string())),
                    (
                        first(),
                        Reason::NotABlob("crates/a/src/gone.rs".to_string())
                    ),
                    (first(), Reason::Duplicate),
                ]
            );
        }

        #[test]
        fn a_block_for_text_that_is_not_a_criterion_is_rejected() {
            let receipt = format!(
                "{PASSING}\ncriterion: Something else.\ntest: crates/a/src/first.rs\nimplementation: crates/a/src/lib.rs\nresult: pass\n"
            );
            assert_eq!(
                reasons(Tree::new().check(ISSUE, &receipt)),
                vec![(Some("Something else.".to_string()), Reason::NotACriterion)]
            );
        }

        #[test]
        fn a_result_fail_with_its_reason_is_rejected_with_the_block() {
            let receipt = PASSING.replacen(
                "result: pass\n",
                "result: fail\nreason: the test does not cover the empty case\n",
                1,
            );
            let Verdict::Rejected(rejections) = Tree::new().check(ISSUE, &receipt) else {
                panic!("expected a rejection");
            };
            assert_eq!(rejections.len(), 1);
            assert_eq!(rejections[0].criterion, first());
            assert_eq!(
                rejections[0].reason,
                Reason::Failed("the test does not cover the empty case".to_string())
            );
            assert_eq!(
                rejections[0].block.as_deref(),
                Some(
                    "criterion: The first thing works.\n\
                     test: crates/a/src/first.rs\n\
                     implementation: crates/a/src/lib.rs\n\
                     result: fail\n\
                     reason: the test does not cover the empty case"
                )
            );
        }

        #[test]
        fn a_result_fail_with_no_reason_is_malformed() {
            let receipt = PASSING.replacen("result: pass\n", "result: fail\n", 1);
            assert!(matches!(
                reasons(Tree::new().check(ISSUE, &receipt)).as_slice(),
                [(c, Reason::Malformed(_))] if *c == first()
            ));
        }

        #[test]
        fn a_result_fail_with_an_empty_reason_is_malformed() {
            let receipt = PASSING.replacen("result: pass\n", "result: fail\nreason:   \n", 1);
            assert_eq!(
                reasons(Tree::new().check(ISSUE, &receipt)),
                vec![(
                    first(),
                    Reason::Malformed("result fail with no reason".to_string())
                )]
            );
        }

        #[test]
        fn a_repeated_reason_line_is_malformed() {
            let receipt =
                PASSING.replacen("result: pass\n", "result: fail\nreason: a\nreason: b\n", 1);
            assert_eq!(
                reasons(Tree::new().check(ISSUE, &receipt)),
                vec![
                    (
                        first(),
                        Reason::Malformed("more than one reason line".to_string())
                    ),
                    (first(), Reason::Failed("a".to_string())),
                ]
            );
        }

        #[test]
        fn a_line_with_no_colon_is_malformed() {
            let receipt = PASSING.replacen(
                "result: pass\n",
                "result: pass\nI checked this by hand\n",
                1,
            );
            assert_eq!(
                reasons(Tree::new().check(ISSUE, &receipt)),
                vec![(
                    first(),
                    Reason::Malformed("a line is not a field".to_string())
                )]
            );
        }

        #[test]
        fn a_result_that_is_neither_pass_nor_fail_is_malformed() {
            for result in ["PASS", "passed", "ok", ""] {
                let receipt = PASSING.replacen("result: pass\n", &format!("result: {result}\n"), 1);
                assert!(
                    matches!(
                        reasons(Tree::new().check(ISSUE, &receipt)).as_slice(),
                        [(c, Reason::Malformed(_))] if *c == first()
                    ),
                    "result: {result}"
                );
            }
        }

        #[test]
        fn a_block_missing_a_field_is_malformed() {
            for field in [
                "test: crates/a/src/first.rs\n",
                "implementation: crates/a/src/lib.rs\n",
                "result: pass\n",
            ] {
                let receipt = PASSING.replacen(field, "", 1);
                assert!(
                    matches!(
                        reasons(Tree::new().check(ISSUE, &receipt)).as_slice(),
                        [(c, Reason::Malformed(_))] if *c == first()
                    ),
                    "without {field}"
                );
            }
        }

        #[test]
        fn a_repeated_criterion_or_result_line_is_malformed() {
            for extra in ["result: pass\n", "criterion: The first thing works.\n"] {
                let receipt =
                    PASSING.replacen("result: pass\n", &format!("result: pass\n{extra}"), 1);
                assert!(
                    matches!(
                        reasons(Tree::new().check(ISSUE, &receipt)).as_slice(),
                        [(c, Reason::Malformed(_))] if *c == first()
                    ),
                    "extra {extra}"
                );
            }
        }

        #[test]
        fn an_unknown_line_in_a_block_is_malformed() {
            let receipt = PASSING.replacen("result: pass\n", "result: pass\nnotes: fine\n", 1);
            assert!(matches!(
                reasons(Tree::new().check(ISSUE, &receipt)).as_slice(),
                [(c, Reason::Malformed(_))] if *c == first()
            ));
        }

        #[test]
        fn a_block_with_no_criterion_line_is_rejected_and_its_criterion_is_missing() {
            let receipt = PASSING.replacen("criterion: The first thing works.\n", "", 1);
            assert_eq!(
                reasons(Tree::new().check(ISSUE, &receipt)),
                vec![
                    (first(), Reason::Missing),
                    (None, Reason::Malformed("no criterion line".to_string())),
                ]
            );
        }
    }

    mod receipt_paths {
        use super::*;

        #[test]
        fn a_test_path_the_caller_did_not_mark_as_a_blob_is_rejected() {
            let receipt = PASSING.replacen("crates/a/src/first.rs", "crates/a/src/untracked.rs", 1);
            assert_eq!(
                reasons(Tree::new().check(ISSUE, &receipt)),
                vec![(
                    first(),
                    Reason::NotABlob("crates/a/src/untracked.rs".to_string())
                )]
            );
        }

        #[test]
        fn an_implementation_path_the_caller_did_not_mark_as_a_blob_is_rejected() {
            let receipt = PASSING.replacen("web/src/Second.tsx", "web/src/Gone.tsx", 1);
            assert_eq!(
                reasons(Tree::new().check(ISSUE, &receipt)),
                vec![(second(), Reason::NotABlob("web/src/Gone.tsx".to_string()))]
            );
        }

        #[test]
        fn a_test_path_with_no_blob_text_given_is_rejected() {
            let mut tree = Tree::new();
            tree.test_texts.remove("crates/a/src/first.rs");
            assert_eq!(
                reasons(tree.check(ISSUE, PASSING)),
                vec![(
                    first(),
                    Reason::NoTestText("crates/a/src/first.rs".to_string())
                )]
            );
        }

        #[test]
        fn a_verified_path_must_be_a_blob() {
            let mut tree = Tree::new();
            tree.blob("docs/specs/x.md");
            let receipt = PASSING.replacen(
                "test: crates/a/src/first.rs",
                "test: verified docs/specs/x.md",
                1,
            );
            assert_eq!(tree.check(ISSUE, &receipt), Verdict::Accepted);
            let receipt = PASSING.replacen(
                "test: crates/a/src/first.rs",
                "test: verified docs/specs/y.md",
                1,
            );
            assert_eq!(
                reasons(tree.check(ISSUE, &receipt)),
                vec![(first(), Reason::NotABlob("docs/specs/y.md".to_string()))]
            );
        }

        #[test]
        fn a_test_path_that_only_starts_with_verified_is_a_suite_test() {
            let mut tree = Tree::new();
            tree.test("verifiedfoo.rs", "#[ignore]\n");
            let receipt =
                PASSING.replacen("test: crates/a/src/first.rs", "test: verifiedfoo.rs", 1);
            assert_eq!(
                reasons(tree.check(ISSUE, &receipt)),
                vec![(first(), Reason::Ignored("verifiedfoo.rs".to_string()))]
            );
        }

        #[test]
        fn a_verified_line_with_no_path_is_malformed() {
            let receipt = PASSING.replacen("test: crates/a/src/first.rs", "test: verified", 1);
            assert!(matches!(
                reasons(Tree::new().check(ISSUE, &receipt)).as_slice(),
                [(c, Reason::Malformed(_))] if *c == first()
            ));
        }

        #[test]
        fn an_empty_path_is_malformed() {
            let receipt =
                PASSING.replacen("implementation: crates/a/src/lib.rs", "implementation:", 1);
            assert!(matches!(
                reasons(Tree::new().check(ISSUE, &receipt)).as_slice(),
                [(c, Reason::Malformed(_))] if *c == first()
            ));
        }

        #[test]
        fn every_repeated_test_and_implementation_path_is_checked_after_the_first() {
            let mut tree = Tree::new();
            tree.test(
                "crates/a/tests/more.rs",
                "#[test]\n#[ignore]\nfn more() {}\n",
            );
            tree.test("crates/a/tests/late.rs", "#[test]\nfn late() {}\n");
            tree.not_executed
                .insert("crates/a/tests/late.rs".to_string());
            let receipt = PASSING.replace(
                "implementation: crates/a/src/lib.rs\n",
                "implementation: crates/a/src/lib.rs\n\
                 test: crates/a/tests/more.rs\n\
                 test: crates/a/tests/late.rs\n\
                 implementation: crates/a/src/gone.rs\n",
            );
            assert_eq!(
                reasons(tree.check(ISSUE, &receipt)),
                vec![
                    (
                        first(),
                        Reason::Ignored("crates/a/tests/more.rs".to_string())
                    ),
                    (
                        first(),
                        Reason::NotExecuted("crates/a/tests/late.rs".to_string())
                    ),
                    (
                        first(),
                        Reason::NotABlob("crates/a/src/gone.rs".to_string())
                    ),
                ]
            );
        }
    }

    mod skip_tokens {
        use super::*;

        #[test]
        fn the_token_that_starts_a_line_is_named_and_is_itself_a_skip() {
            for (text, token) in [
                ("#[test]\n    #[ignore = \"slow\"]\nfn a() {}\n", "#[ignore"),
                ("it.skip('a', () => {});\n", "it.skip"),
                ("\ttest.skip.each([1])('a', () => {});\n", "test.skip"),
                ("describe.skip('a', () => {\n", "describe.skip"),
            ] {
                assert_eq!(skip_token(text), Some(token), "{text}");
                assert_eq!(skip_token(token), Some(token));
                assert!(skips(text) && skips(token), "{text}");
            }
        }

        #[test]
        fn the_first_line_that_starts_with_a_token_names_it() {
            assert_eq!(
                skip_token("test.skip('a', () => {});\nit.skip('b', () => {});\n"),
                Some("test.skip")
            );
            assert_eq!(
                skip_token("it.skip('b', () => {});\ntest.skip('a', () => {});\n"),
                Some("it.skip")
            );
        }

        #[test]
        fn a_text_with_no_token_at_the_start_of_a_line_has_none() {
            for text in [
                "",
                "#[test]\nfn a() {}\n",
                "#[test] #[ignore]\nfn a() {}\n",
                "#[ignored_by_nothing]\nfn a() {}\n",
                "it.skipIf(true)('a', () => {});\n",
                "test.skip_all();\n",
            ] {
                assert_eq!(skip_token(text), None, "{text}");
                assert!(!skips(text), "{text}");
            }
        }
    }

    mod ignored_and_skipped {
        use super::*;

        fn with_first_test(text: &str) -> Tree {
            let mut tree = Tree::new();
            tree.test("crates/a/src/first.rs", text);
            tree
        }

        fn ignored() -> Vec<(Option<String>, Reason)> {
            vec![(
                first(),
                Reason::Ignored("crates/a/src/first.rs".to_string()),
            )]
        }

        #[test]
        fn a_rust_ignore_on_its_own_line_is_rejected() {
            for line in [
                "#[ignore]",
                "    #[ignore]",
                "#[ignore = \"slow\"]",
                "\t#[ignore]  ",
            ] {
                let tree = with_first_test(&format!("#[test]\n{line}\nfn first() {{}}\n"));
                assert_eq!(reasons(tree.check(ISSUE, PASSING)), ignored(), "{line}");
            }
        }

        #[test]
        fn a_vitest_skip_on_its_own_line_is_rejected() {
            for line in [
                "it.skip('works', () => {});",
                "  test.skip(\"works\", () => {});",
                "describe.skip('group', () => {",
                "it.skip.each([1])('x', () => {});",
                "test.skip ('works', () => {});",
            ] {
                let mut tree = Tree::new();
                tree.test("web/src/Second.test.tsx", &format!("{line}\n"));
                assert_eq!(
                    reasons(tree.check(ISSUE, PASSING)),
                    vec![(
                        second(),
                        Reason::Ignored("web/src/Second.test.tsx".to_string())
                    )],
                    "{line}"
                );
            }
        }

        #[test]
        fn a_token_that_is_not_the_start_of_its_line_or_is_a_longer_name_is_not_rejected() {
            for text in [
                "#[test]\nfn first() { let s = \"#[ignore]\"; }\n",
                "#[test] #[ignore]\nfn first() {}\n",
                "#[ignored_by_nothing]\nfn first() {}\n",
                "#[test]\nfn first() {} it.skip('x')\n",
                "fn it_skip() {}\nlet a = it.skipped;\n",
                "it.skipIf(true)('x', () => {});\n",
            ] {
                let tree = with_first_test(text);
                assert_eq!(tree.check(ISSUE, PASSING), Verdict::Accepted, "{text}");
            }
        }

        #[test]
        fn a_verified_path_is_not_rejected_for_an_ignore_or_a_skip() {
            let mut tree = Tree::new();
            tree.test(
                "crates/a/tests/contract.rs",
                "#[test]\n#[ignore]\nfn contract() {}\nit.skip('x');\n",
            );
            let receipt = PASSING.replacen(
                "test: crates/a/src/first.rs",
                "test: verified crates/a/tests/contract.rs",
                1,
            );
            assert_eq!(tree.check(ISSUE, &receipt), Verdict::Accepted);
        }

        #[test]
        fn a_test_path_the_suite_did_not_execute_is_rejected() {
            let mut tree = Tree::new();
            tree.not_executed
                .insert("web/src/Second.test.tsx".to_string());
            assert_eq!(
                reasons(tree.check(ISSUE, PASSING)),
                vec![(
                    second(),
                    Reason::NotExecuted("web/src/Second.test.tsx".to_string())
                )]
            );
        }

        #[test]
        fn a_skipped_test_path_the_suite_did_not_execute_is_rejected_once_as_ignored() {
            let mut tree = Tree::new();
            tree.test("web/src/Second.test.tsx", "it.skip('works', () => {});\n");
            tree.not_executed
                .insert("web/src/Second.test.tsx".to_string());
            assert_eq!(
                reasons(tree.check(ISSUE, PASSING)),
                vec![(
                    second(),
                    Reason::Ignored("web/src/Second.test.tsx".to_string())
                )]
            );
        }

        #[test]
        fn a_verified_path_in_the_not_executed_set_is_not_rejected() {
            let mut tree = Tree::new();
            tree.blob("docs/specs/x.md");
            tree.not_executed.insert("docs/specs/x.md".to_string());
            let receipt = PASSING.replacen(
                "test: crates/a/src/first.rs",
                "test: verified docs/specs/x.md",
                1,
            );
            assert_eq!(tree.check(ISSUE, &receipt), Verdict::Accepted);
        }

        #[test]
        fn an_empty_not_executed_set_rejects_nothing_extra() {
            let tree = Tree::new();
            assert!(tree.not_executed.is_empty());
            assert_eq!(tree.check(ISSUE, PASSING), Verdict::Accepted);
        }
    }

    mod session_wrote {
        use super::*;

        const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

        fn wrote(paths: &[&str]) -> bool {
            let status: Vec<String> = paths.iter().map(|path| path.to_string()).collect();
            read_only_session_wrote(SHA, Some(SHA), &status)
        }

        #[test]
        fn a_clean_worktree_with_no_commit_did_not_write() {
            assert!(!wrote(&[]));
            assert!(!read_only_session_wrote(
                SHA,
                Some(&SHA.to_uppercase()),
                &[]
            ));
        }

        #[test]
        fn a_commit_in_the_worktree_wrote() {
            let moved = "f".repeat(40);
            assert!(read_only_session_wrote(SHA, Some(&moved), &[]));
            assert!(read_only_session_wrote(
                SHA,
                Some(&moved),
                &[".factory/ac-receipt.txt".to_owned()]
            ));
            assert!(read_only_session_wrote(SHA, Some(""), &[]));
        }

        #[test]
        fn a_head_no_worker_named_is_no_commit_and_its_paths_still_count() {
            assert!(!read_only_session_wrote(SHA, None, &[]));
            assert!(read_only_session_wrote(
                SHA,
                None,
                &["README.md".to_owned()]
            ));
        }

        #[test]
        fn a_job_whose_read_has_an_empty_head_made_no_commit_and_its_paths_still_count() {
            assert!(!read_only_job_wrote(SHA, "", &[]));
            assert!(read_only_job_wrote(SHA, "", &["README.md".to_owned()]));
            assert!(!read_only_job_wrote(SHA, SHA, &[]));
            assert!(read_only_job_wrote(SHA, &"f".repeat(40), &[]));
        }

        #[test]
        fn a_path_outside_factory_wrote() {
            assert!(wrote(&["crates/a/src/lib.rs"]));
            assert!(wrote(&[".factory-other/x"]));
            assert!(wrote(&[".factoryx"]));
            assert!(wrote(&[".factory/ac-receipt.txt", "README.md"]));
        }

        #[test]
        fn a_receipt_in_a_factory_folder_below_the_top_of_the_worktree_wrote() {
            assert!(wrote(&[
                "packages/capabilities-cli/.factory/ac-receipt.txt"
            ]));
        }

        #[test]
        fn a_path_under_factory_does_not_count() {
            assert!(!wrote(&[
                ".factory/ac-receipt.txt",
                ".factory/",
                ".factory"
            ]));
        }
    }

    mod named_paths {
        use super::*;

        fn set(items: &[&str]) -> BTreeSet<String> {
            items.iter().map(|item| (*item).to_owned()).collect()
        }

        #[test]
        fn every_test_and_implementation_path_is_named_and_a_verified_one_is_no_test() {
            let receipt = "criterion: One.\n\
                test: crates/a/tests/one.rs\n\
                test: verified docs/spec.md\n\
                implementation: crates/a/src/lib.rs\n\
                result: pass\n\
                \n\
                criterion: Two.\n\
                test: crates/a/tests/one.rs\n\
                test: web/src/Two.test.tsx\n\
                implementation: web/src/Two.tsx\n\
                implementation: crates/a/src/lib.rs\n\
                result: pass\n";

            let named = named_paths(receipt);

            assert_eq!(
                named.paths,
                set(&[
                    "crates/a/tests/one.rs",
                    "docs/spec.md",
                    "crates/a/src/lib.rs",
                    "web/src/Two.test.tsx",
                    "web/src/Two.tsx",
                ])
            );
            assert_eq!(
                named.tests,
                set(&["crates/a/tests/one.rs", "web/src/Two.test.tsx"])
            );
        }

        #[test]
        fn an_empty_path_is_not_named() {
            let receipt = "criterion: One.\n\
                test: verified\n\
                test:\n\
                implementation:\n\
                result: pass\n";

            assert_eq!(named_paths(receipt), NamedPaths::default());
        }

        #[test]
        fn a_receipt_with_no_blocks_names_nothing() {
            assert_eq!(named_paths(""), NamedPaths::default());
            assert_eq!(named_paths("\n\n"), NamedPaths::default());
        }
    }

    mod setup_skipped {
        use super::*;

        const RECEIPT: &str = "criterion: One.\n\
            test: crates/a/tests/one.rs\n\
            test: verified docs/spec.md\n\
            implementation: crates/a/src/lib.rs\n\
            result: pass\n\
            \n\
            criterion: Two.\n\
            test: web/src/Two.test.tsx\n\
            implementation: web/src/Two.tsx\n\
            result: pass\n";

        fn set(items: &[&str]) -> BTreeSet<String> {
            items.iter().map(|item| (*item).to_owned()).collect()
        }

        #[test]
        fn a_test_path_on_a_skipped_ignored_or_not_run_line_is_not_executed() {
            let output = "$ cargo test\n\
                test crates/a/tests/one.rs::one ... ignored\n\
                web/src/Two.test.tsx (1 test | 1 SKIPPED)\n";

            assert_eq!(
                not_executed(RECEIPT, output),
                set(&["crates/a/tests/one.rs", "web/src/Two.test.tsx"])
            );
            assert_eq!(
                not_executed(RECEIPT, "crates/a/tests/one.rs: Not Run\n"),
                set(&["crates/a/tests/one.rs"])
            );
        }

        #[test]
        fn a_test_path_on_a_line_that_ran_is_executed() {
            let output = "test crates/a/tests/one.rs::one ... ok\n\
                web/src/Two.test.tsx passed\n\
                3 tests skipped elsewhere\n";

            assert!(not_executed(RECEIPT, output).is_empty());
        }

        #[test]
        fn a_verified_path_and_an_implementation_path_are_never_not_executed() {
            let output =
                "docs/spec.md skipped\ncrates/a/src/lib.rs ignored\nweb/src/Two.tsx not run\n";

            assert!(not_executed(RECEIPT, output).is_empty());
        }

        #[test]
        fn a_test_path_inside_a_longer_path_on_a_skipped_line_is_executed() {
            let output = "test xcrates/a/tests/one.rs::one ... ignored\n\
                other/crates/a/tests/one.rs skipped\n\
                crates/a/tests/one.rs.orig not run\n\
                apps/web/src/Two.test.tsx (1 test | 1 skipped)\n";

            assert!(not_executed(RECEIPT, output).is_empty());
        }

        #[test]
        fn no_setup_output_marks_nothing() {
            assert!(not_executed(RECEIPT, "").is_empty());
            assert!(not_executed("", "crates/a/tests/one.rs skipped\n").is_empty());
        }
    }

    mod needs_a_person_lines {
        use super::*;

        const ONE_NEEDS_A_PERSON: &str = "criterion: The first thing works.\n\
            test: crates/a/src/first.rs\n\
            implementation: crates/a/src/lib.rs\n\
            result: pass\n\
            reason: needs a person:   the pull request names the flag  \n\
            \n\
            criterion: The second thing works.\n\
            test: web/src/Second.test.tsx\n\
            implementation: web/src/Second.tsx\n\
            result: pass\n\
            reason: not seen here: whether the web job passes\n";

        fn listed(tree: &Tree, issue_body: &str, receipt: &str) -> Vec<NeedsPerson> {
            needs_a_person(&Attempt {
                issue_body,
                receipt,
                blobs: &tree.blobs,
                test_texts: &tree.test_texts,
                not_executed: &tree.not_executed,
            })
        }

        fn item(criterion: &str, what: &str) -> NeedsPerson {
            NeedsPerson {
                criterion: criterion.to_string(),
                what: what.to_string(),
            }
        }

        #[test]
        fn a_passing_block_whose_reason_needs_a_person_is_listed_with_the_text_after_the_prefix() {
            let tree = Tree::new();

            assert_eq!(tree.check(ISSUE, ONE_NEEDS_A_PERSON), Verdict::Accepted);
            assert_eq!(
                listed(&tree, ISSUE, ONE_NEEDS_A_PERSON),
                vec![item(
                    "The first thing works.",
                    "the pull request names the flag"
                )]
            );
        }

        #[test]
        fn every_criterion_that_needs_a_person_is_listed_in_the_issue_order() {
            let tree = Tree::new();
            let receipt = "criterion: The second thing works.\n\
                test: web/src/Second.test.tsx\n\
                implementation: web/src/Second.tsx\n\
                result: pass\n\
                reason: needs a person: a person opens the page\n\
                \n\
                criterion: The first thing works.\n\
                test: crates/a/src/first.rs\n\
                implementation: crates/a/src/lib.rs\n\
                result: pass\n\
                reason: needs a person: the run takes under a second\n";

            assert_eq!(tree.check(ISSUE, receipt), Verdict::Accepted);
            assert_eq!(
                listed(&tree, ISSUE, receipt),
                vec![
                    item("The first thing works.", "the run takes under a second"),
                    item("The second thing works.", "a person opens the page"),
                ]
            );
        }

        #[test]
        fn a_not_seen_here_reason_another_reason_and_no_reason_are_not_listed() {
            let tree = Tree::new();
            let receipt = "criterion: The first thing works.\n\
                test: crates/a/src/first.rs\n\
                implementation: crates/a/src/lib.rs\n\
                result: pass\n\
                reason: not seen here: whether the test job passes\n\
                \n\
                criterion: The second thing works.\n\
                test: web/src/Second.test.tsx\n\
                implementation: web/src/Second.tsx\n\
                result: pass\n\
                reason: the test pins it, needs a person: no\n";

            assert_eq!(tree.check(ISSUE, receipt), Verdict::Accepted);
            assert!(listed(&tree, ISSUE, receipt).is_empty());
            assert_eq!(tree.check(ISSUE, PASSING), Verdict::Accepted);
            assert!(listed(&tree, ISSUE, PASSING).is_empty());
        }

        #[test]
        fn a_rejected_receipt_lists_nothing() {
            let tree = Tree::new();
            let receipt = ONE_NEEDS_A_PERSON.replace("web/src/Second.tsx", "web/src/Gone.tsx");

            assert!(matches!(tree.check(ISSUE, &receipt), Verdict::Rejected(_)));
            assert!(listed(&tree, ISSUE, &receipt).is_empty());
        }

        #[test]
        fn an_issue_with_no_criteria_lists_nothing() {
            let tree = Tree::new();
            let body = "## Outcome\n\nSomething.\n";

            assert_eq!(tree.check(body, ONE_NEEDS_A_PERSON), Verdict::Absent);
            assert!(listed(&tree, body, ONE_NEEDS_A_PERSON).is_empty());
        }

        #[test]
        fn a_criterion_written_twice_in_the_issue_is_listed_once() {
            let tree = Tree::new();
            let body = format!("{ISSUE}\n## Acceptance criteria\n\n- [ ] The first thing works.\n");

            assert_eq!(tree.check(&body, ONE_NEEDS_A_PERSON), Verdict::Accepted);
            assert_eq!(
                listed(&tree, &body, ONE_NEEDS_A_PERSON),
                vec![item(
                    "The first thing works.",
                    "the pull request names the flag"
                )]
            );
        }
    }

    mod unprefixed_criterion_lines {
        use super::*;

        const COLON: &str = "1. In `src/a.rs`, `check` reads: the first line.";

        fn issue() -> String {
            format!(
                "## Acceptance criteria\n\n- [ ] {COLON}\n- [x] The second thing works.\n\n## Notes\n"
            )
        }

        fn colon() -> Option<String> {
            Some(COLON.to_string())
        }

        fn unprefixed() -> String {
            format!(
                "  {COLON}  \n\
                 test: crates/a/src/first.rs\n\
                 implementation: crates/a/src/lib.rs\n\
                 result: pass\n\
                 \n\
                 The second thing works.\n\
                 test: web/src/Second.test.tsx\n\
                 implementation: web/src/Second.tsx\n\
                 result: pass\n"
            )
        }

        fn listed(issue_body: &str, receipt: &str) -> Vec<NeedsPerson> {
            let tree = Tree::new();
            needs_a_person(&Attempt {
                issue_body,
                receipt,
                blobs: &tree.blobs,
                test_texts: &tree.test_texts,
                not_executed: &tree.not_executed,
            })
        }

        #[test]
        fn a_receipt_of_two_criteria_without_the_prefix_is_accepted() {
            assert_eq!(
                Tree::new().check(&issue(), &unprefixed()),
                Verdict::Accepted
            );
        }

        #[test]
        fn one_block_with_the_prefix_and_one_without_is_accepted() {
            let receipt = unprefixed().replacen(
                "The second thing works.\n",
                "criterion: The second thing works.\n",
                1,
            );
            assert_eq!(Tree::new().check(&issue(), &receipt), Verdict::Accepted);
            let receipt = PASSING.replacen(
                "criterion: The first thing works.\n",
                "The first thing works.\n",
                1,
            );
            assert_eq!(Tree::new().check(ISSUE, &receipt), Verdict::Accepted);
        }

        #[test]
        fn a_first_line_one_word_off_the_criterion_is_rejected_as_today() {
            let receipt = PASSING.replacen(
                "criterion: The first thing works.\n",
                "The first thing runs.\n",
                1,
            );
            assert_eq!(
                reasons(Tree::new().check(ISSUE, &receipt)),
                vec![
                    (first(), Reason::Missing),
                    (None, Reason::Malformed("no criterion line".to_string())),
                ]
            );
        }

        #[test]
        fn a_criterion_line_without_the_prefix_that_is_not_first_is_rejected_as_today() {
            let receipt = PASSING.replacen(
                "criterion: The first thing works.\ntest: crates/a/src/first.rs\n",
                "test: crates/a/src/first.rs\nThe first thing works.\n",
                1,
            );
            assert_eq!(
                reasons(Tree::new().check(ISSUE, &receipt)),
                vec![
                    (first(), Reason::Missing),
                    (None, Reason::Malformed("no criterion line".to_string())),
                ]
            );
        }

        #[test]
        fn a_block_with_a_criterion_line_elsewhere_reads_its_first_line_as_today() {
            let receipt = PASSING.replacen(
                "criterion: The first thing works.\n",
                "The first thing works.\ncriterion: The first thing works.\n",
                1,
            );
            assert_eq!(
                reasons(Tree::new().check(ISSUE, &receipt)),
                vec![(
                    first(),
                    Reason::Malformed("a line is not a field".to_string())
                )]
            );
        }

        #[test]
        fn an_unprefixed_block_with_result_fail_is_rejected_with_its_reason() {
            let receipt = unprefixed().replacen(
                "result: pass\n",
                "result: fail\nreason: the colon case has no test\n",
                1,
            );
            assert_eq!(
                reasons(Tree::new().check(&issue(), &receipt)),
                vec![(
                    colon(),
                    Reason::Failed("the colon case has no test".to_string())
                )]
            );
        }

        #[test]
        fn a_prefixed_and_an_unprefixed_block_for_one_criterion_are_a_duplicate() {
            let block = format!(
                "criterion: {COLON}\n\
                 test: crates/a/src/first.rs\n\
                 implementation: crates/a/src/lib.rs\n\
                 result: pass\n"
            );
            for receipt in [
                format!("{}\n{block}", unprefixed()),
                format!("{block}\n{}", unprefixed()),
            ] {
                assert_eq!(
                    reasons(Tree::new().check(&issue(), &receipt)),
                    vec![(colon(), Reason::Duplicate)],
                    "{receipt}"
                );
            }
            let twice = unprefixed().split("\n\n").next().unwrap().to_string();
            let receipt = format!("{}\n{twice}\n", unprefixed());
            assert_eq!(
                reasons(Tree::new().check(&issue(), &receipt)),
                vec![(colon(), Reason::Duplicate)]
            );
        }

        #[test]
        fn an_unprefixed_block_missing_a_field_or_naming_a_path_not_in_the_tree_is_rejected() {
            for (from, to, reason) in [
                (
                    "test: crates/a/src/first.rs\n",
                    "",
                    Reason::Malformed("no test line".to_string()),
                ),
                (
                    "implementation: crates/a/src/lib.rs\n",
                    "",
                    Reason::Malformed("no implementation line".to_string()),
                ),
                (
                    "result: pass\n",
                    "",
                    Reason::Malformed("no result line".to_string()),
                ),
                (
                    "crates/a/src/lib.rs",
                    "crates/a/src/gone.rs",
                    Reason::NotABlob("crates/a/src/gone.rs".to_string()),
                ),
            ] {
                let receipt = unprefixed().replacen(from, to, 1);
                assert_eq!(
                    reasons(Tree::new().check(&issue(), &receipt)),
                    vec![(colon(), reason)],
                    "{from}"
                );
            }
        }

        #[test]
        fn needs_a_person_lists_the_item_of_an_unprefixed_block() {
            let receipt = unprefixed().replacen(
                "result: pass\n",
                "result: pass\nreason: needs a person: a person reads the receipt\n",
                1,
            );
            assert_eq!(Tree::new().check(&issue(), &receipt), Verdict::Accepted);
            assert_eq!(
                listed(&issue(), &receipt),
                vec![NeedsPerson {
                    criterion: COLON.to_string(),
                    what: "a person reads the receipt".to_string(),
                }]
            );
        }

        #[test]
        fn the_paths_named_by_an_unprefixed_block_are_the_same() {
            let prefixed = unprefixed()
                .replacen(
                    &format!("  {COLON}  \n"),
                    &format!("criterion: {COLON}\n"),
                    1,
                )
                .replacen(
                    "The second thing works.\n",
                    "criterion: The second thing works.\n",
                    1,
                );
            assert_eq!(named_paths(&unprefixed()), named_paths(&prefixed));
        }
    }
}
