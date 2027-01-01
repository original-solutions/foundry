use crate::factory::gate_spend::{self, Open};
use crate::factory::github::IssueComment;
use crate::workspaces::review_result::{
    COMMIT_LINE, EXIT_LINE, FINDING_LINE, LAST_LINE, ReviewExit, STATE_LINE,
};
use foundry_proto::factory::IssueKey;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub status: String,
    pub round: u64,
    pub score: String,
    pub head: String,
    pub open: Open,
    pub settled: u64,
    pub comment: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    None,
    Round {
        round: u64,
        head: String,
        settled: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultFile {
    pub commit: String,
    pub exit: i64,
    pub state: Option<State>,
    pub findings: Vec<String>,
    pub last: Option<Saved>,
}

#[derive(Debug, Clone, Copy)]
pub struct Round<'a> {
    pub gated: &'a str,
    pub head: &'a str,
    pub state_must_name: Option<&'a Saved>,
    pub arbiter_settled: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    HeadMoved { saved: Option<Saved> },
    StateChanged,
    Pass(Saved),
    Findings { saved: Saved, findings: Vec<String> },
    CouldNotRun { saved: Option<Saved> },
    HandedOff,
    FileChanged,
    NoChange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stuck {
    RoundsSpent,
    NoProgress,
    NoChange,
    FileChanged,
    StateChanged,
    HandedOff,
    CouldNotRun,
}

impl Stuck {
    pub fn reason(self) -> &'static str {
        match self {
            Stuck::RoundsSpent => gate_spend::Stuck::ReviewRoundsSpent.reason(),
            Stuck::NoProgress => gate_spend::Stuck::ReviewNoProgress.reason(),
            Stuck::NoChange => "review-no-change",
            Stuck::FileChanged => "review-file-changed",
            Stuck::StateChanged => "review-state-changed",
            Stuck::HandedOff => "review-handed-off",
            Stuck::CouldNotRun => "review-could-not-run",
        }
    }
}

impl Outcome {
    pub fn stuck(&self) -> Option<Stuck> {
        match self {
            Outcome::StateChanged => Some(Stuck::StateChanged),
            Outcome::HandedOff => Some(Stuck::HandedOff),
            Outcome::FileChanged => Some(Stuck::FileChanged),
            Outcome::NoChange => Some(Stuck::NoChange),
            Outcome::HeadMoved { .. }
            | Outcome::Pass(_)
            | Outcome::Findings { .. }
            | Outcome::CouldNotRun { .. } => None,
        }
    }
}

const VERDICT_LINE: &str = "review-gate:";

pub fn parse(bytes: &[u8]) -> Option<ResultFile> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut lines = text
        .lines()
        .filter(|line| !line.starts_with(VERDICT_LINE))
        .peekable();
    let commit = nonempty(lines.next()?.strip_prefix(COMMIT_LINE)?)?.to_string();
    let exit = lines.next()?.strip_prefix(EXIT_LINE)?.parse().ok()?;
    let state = match lines.peek().and_then(|line| line.strip_prefix(STATE_LINE)) {
        Some(value) => {
            lines.next();
            Some(state(value)?)
        }
        None => None,
    };
    let mut findings = Vec::new();
    while let Some(value) = lines
        .peek()
        .and_then(|line| line.strip_prefix(FINDING_LINE))
    {
        findings.push(value.to_string());
        lines.next();
    }
    let last = match lines.next() {
        Some(line) => {
            let mut last = saved(line.strip_prefix(LAST_LINE)?)?;
            last.open.ids = open_ids(&findings);
            Some(last)
        }
        None => None,
    };
    if lines.next().is_some() {
        return None;
    }
    Some(ResultFile {
        commit,
        exit,
        state,
        findings,
        last,
    })
}

const FIELD: &str = " | ";
const MISSING_ID: &str = "null";

fn open_ids(findings: &[String]) -> Vec<String> {
    let mut ids = Vec::with_capacity(findings.len());
    for finding in findings {
        let id = finding.split(FIELD).next().unwrap_or_default().trim();
        if id.is_empty()
            || id == MISSING_ID
            || id.contains(|c: char| c.is_whitespace() || c == ',')
            || ids.iter().any(|seen| seen == id)
        {
            return Vec::new();
        }
        ids.push(id.to_string());
    }
    ids
}

fn nonempty(text: &str) -> Option<&str> {
    (!text.is_empty()).then_some(text)
}

fn state(value: &str) -> Option<State> {
    if value == "none" {
        return Some(State::None);
    }
    match value.split(' ').collect::<Vec<_>>()[..] {
        ["round", round, "head", head] => Some(State::Round {
            round: round.parse().ok()?,
            head: nonempty(head)?.to_string(),
            settled: 0,
        }),
        ["round", round, "head", head, "settled", settled] => Some(State::Round {
            round: round.parse().ok()?,
            head: nonempty(head)?.to_string(),
            settled: settled.parse().ok()?,
        }),
        _ => None,
    }
}

fn saved(value: &str) -> Option<Saved> {
    let mut parts = value.split(' ').collect::<Vec<_>>();
    let settled = match parts.iter().position(|part| *part == "settled") {
        Some(at) if at + 1 < parts.len() => {
            let count = parts[at + 1].parse().ok()?;
            parts.drain(at..at + 2);
            count
        }
        Some(_) => return None,
        None => 0,
    };
    match parts[..] {
        [
            VERDICT_LINE,
            status,
            "round",
            round,
            "score",
            score,
            "head",
            head,
            "open",
            open,
            "comment",
            comment,
        ] => {
            let (blockers, actions) = open.split_once('/')?;
            Some(Saved {
                status: nonempty(status)?.to_string(),
                round: round.parse().ok()?,
                score: nonempty(score.strip_suffix("/5")?)?.to_string(),
                head: nonempty(head)?.to_string(),
                open: Open {
                    blockers: blockers.parse().ok()?,
                    actions: actions.parse().ok()?,
                    ids: Vec::new(),
                },
                settled,
                comment: nonempty(comment)?.to_string(),
            })
        }
        _ => None,
    }
}

fn same_head(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn names(state: &State, saved: &Saved, arbiter_settled: u64) -> bool {
    match state {
        State::None => false,
        State::Round {
            round,
            head,
            settled,
        } => {
            *round == saved.round
                && same_head(head, &saved.head)
                && *settled <= saved.settled + arbiter_settled
        }
    }
}

pub fn verdict(bytes: &[u8], round: &Round) -> Option<Outcome> {
    let file = parse(bytes)?;
    if !same_head(&file.commit, round.gated) {
        return None;
    }
    if !same_head(round.head, round.gated) {
        return Some(Outcome::HeadMoved { saved: file.last });
    }
    let exit = u8::try_from(file.exit)
        .ok()
        .and_then(|code| ReviewExit::try_from(code).ok());
    let decided_by_code = matches!(exit, Some(ReviewExit::HandedOff | ReviewExit::FileChanged));
    if !decided_by_code
        && let (Some(state), Some(saved)) = (&file.state, round.state_must_name)
        && !names(state, saved, round.arbiter_settled)
    {
        return Some(Outcome::StateChanged);
    }
    Some(match exit {
        Some(ReviewExit::Done) => Outcome::Pass(
            file.last
                .filter(|last| last.status == "done" && last.score == "5")
                .filter(|last| same_head(&last.head, &file.commit))?,
        ),
        Some(ReviewExit::Open) => Outcome::Findings {
            saved: file
                .last
                .filter(|last| last.status == "open")
                .filter(|last| same_head(&last.head, &file.commit))?,
            findings: file.findings,
        },
        Some(ReviewExit::HandedOff) => Outcome::HandedOff,
        Some(ReviewExit::FileChanged) => Outcome::FileChanged,
        Some(ReviewExit::NoChange) => Outcome::NoChange,
        Some(
            ReviewExit::NotStarted
            | ReviewExit::DiffFailed
            | ReviewExit::StateFailed
            | ReviewExit::BranchFailed
            | ReviewExit::ReviewFailed
            | ReviewExit::PostFailed
            | ReviewExit::TimedOut
            | ReviewExit::WriteFailed
            | ReviewExit::Incomplete
            | ReviewExit::Stale,
        )
        | None => Outcome::CouldNotRun { saved: file.last },
    })
}

pub const POSTED_MARKER: &str = "<!-- review-gate-v2:comment -->";
pub(crate) const POSTED_STATE: &str = "<!-- review-gate-v2:state ";
pub(crate) const POSTED_STATE_END: &str = " -->";
pub(crate) const POSTED_HANDED_OFF: &str = "<!-- review-gate-v2:handed-off -->";

#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) fn posted_state_block(state: &serde_json::Value) -> String {
    format!(
        "{POSTED_STATE}{}{POSTED_STATE_END}\n",
        crate::base64::encode(state.to_string().as_bytes())
    )
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) fn posted_round_state(status: &str, score: i64, head: &str) -> serde_json::Value {
    serde_json::json!({
        "round": 2,
        "head": head,
        "tool_version": "2.0",
        "findings": [],
        "score": score,
        "status": status,
    })
}

pub(crate) fn last_state_block(body: &str) -> Option<&str> {
    let mut last = None;
    let mut rest = body;
    while let Some(at) = rest.find(POSTED_STATE) {
        let after = &rest[at + POSTED_STATE.len()..];
        let end = after.find(char::is_whitespace).unwrap_or(after.len());
        if after[end..].starts_with(POSTED_STATE_END) {
            last = Some(&after[..end]);
            rest = &after[end + POSTED_STATE_END.len()..];
        } else {
            rest = after;
        }
    }
    last
}

fn block_pass(state: &serde_json::Value) -> Result<(), String> {
    if state.get("status").and_then(serde_json::Value::as_str) != Some("done") {
        return Err("review-gate's posted round is not done".to_owned());
    }
    let score = state
        .get("score")
        .filter(|score| score.is_i64() || score.is_u64())
        .and_then(serde_json::Value::as_i64);
    match score {
        Some(5) => Ok(()),
        Some(score) => Err(format!("review-gate's posted round scored {score}/5")),
        None => Err("review-gate's posted round has no score".to_owned()),
    }
}

fn shown_verdict(body: &str) -> Option<(i64, u64, &str)> {
    let line = body
        .strip_prefix(POSTED_MARKER)?
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('>'))?;
    let (_, rest) = line.split_once("score **")?;
    let (score, rest) = rest.split_once("/5** · round ")?;
    let (round, status) = rest.split_once(" · ")?;
    Some((score.parse().ok()?, round.parse().ok()?, status.trim()))
}

fn cut_pass(body: &str, state: &serde_json::Value) -> Result<(), String> {
    let round = state
        .get("round")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| "review-gate's cut comment holds no round number".to_owned())?;
    let (score, shown, status) = shown_verdict(body)
        .ok_or_else(|| "review-gate's cut comment shows no verdict line".to_owned())?;
    if status != "done" {
        return Err("review-gate's cut comment shows a round that is not done".to_owned());
    }
    if score != 5 {
        return Err(format!(
            "review-gate's cut comment shows a round that scored {score}/5"
        ));
    }
    if shown != round {
        return Err(format!(
            "review-gate's cut comment shows round {shown}, not its posted round {round}"
        ));
    }
    Ok(())
}

pub fn posted_pass(comments: &[IssueComment], poster: &str, head: &str) -> Result<(), String> {
    let comment = comments
        .iter()
        .filter(|comment| {
            comment
                .author
                .as_deref()
                .is_some_and(|author| author.eq_ignore_ascii_case(poster))
                && comment.body.starts_with(POSTED_MARKER)
        })
        .min_by_key(|comment| comment.id)
        .ok_or_else(|| format!("the pull request has no review-gate comment from {poster}"))?;
    let Some(block) = last_state_block(&comment.body) else {
        return Err(if comment.body.contains(POSTED_HANDED_OFF) {
            "review-gate's comment was handed to a person".to_owned()
        } else {
            "review-gate's comment holds no round".to_owned()
        });
    };
    let state = crate::base64::decode(block)
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .filter(serde_json::Value::is_object)
        .ok_or_else(|| "review-gate's state in its comment is corrupt".to_owned())?;
    if state.get("status").is_none() && state.get("score").is_none() {
        cut_pass(&comment.body, &state)?;
    } else {
        block_pass(&state)?;
    }
    match state.get("head").and_then(serde_json::Value::as_str) {
        Some(posted) if same_head(posted, head) => Ok(()),
        _ => Err("review-gate's posted round is on another head".to_owned()),
    }
}

pub fn request_body(pr_body: &str, issue: IssueKey, issue_body: &str) -> String {
    format!("{pr_body}\n\n## Issue {issue:#}\n\n{issue_body}")
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::*;

    const GATED: &str = "4f1c2d3e5a6b7c8d9e0f1a2b3c4d5e6f7a8b9c0d";
    const OTHER: &str = "0123456789abcdef0123456789abcdef01234567";
    const URL: &str = "https://github.com/o/r/pull/7#issuecomment-99";

    fn last(status: &str, round: u64, open: (u64, u64)) -> String {
        format!(
            "review-gate: {status} round {round} score {}/5 head {GATED} open {}/{} comment {URL}",
            if status == "done" { 5 } else { 3 },
            open.0,
            open.1
        )
    }

    fn saved(status: &str, round: u64, open: (u64, u64)) -> Saved {
        saved_with(status, round, open, &[])
    }

    fn saved_with(status: &str, round: u64, open: (u64, u64), ids: &[&str]) -> Saved {
        Saved {
            status: status.to_string(),
            round,
            score: if status == "done" { "5" } else { "3" }.to_string(),
            head: GATED.to_string(),
            open: Open {
                blockers: open.0,
                actions: open.1,
                ids: ids.iter().map(|id| (*id).to_string()).collect(),
            },
            settled: 0,
            comment: URL.to_string(),
        }
    }

    fn file(exit: i64, state: Option<&str>, findings: &[&str], last: Option<&str>) -> String {
        let mut text = format!("commit: {GATED}\nexit: {exit}\n");
        if let Some(state) = state {
            text.push_str(&format!("review-gate-state: {state}\n"));
        }
        for finding in findings {
            text.push_str(&format!("finding: {finding}\n"));
        }
        if let Some(last) = last {
            text.push_str(&format!("last: {last}\n"));
        }
        text
    }

    fn unmoved() -> Round<'static> {
        Round {
            gated: GATED,
            head: GATED,
            state_must_name: None,
            arbiter_settled: 0,
        }
    }

    fn decide(text: &str) -> Option<Outcome> {
        verdict(text.as_bytes(), &unmoved())
    }

    mod result_file {
        use super::*;

        #[test]
        fn a_file_of_the_shape_review_round_writes_parses_into_its_lines() {
            let text = file(
                10,
                Some(&format!("round 2 head {OTHER}")),
                &[
                    "F1 | blocker | src/a.rs:12 | two lines | fix: do this",
                    "F2 | action | - | no site | fix: add one",
                ],
                Some(&last("open", 3, (1, 1))),
            );
            assert_eq!(
                parse(text.as_bytes()),
                Some(ResultFile {
                    commit: GATED.to_string(),
                    exit: 10,
                    state: Some(State::Round {
                        round: 2,
                        head: OTHER.to_string(),
                        settled: 0,
                    }),
                    findings: vec![
                        "F1 | blocker | src/a.rs:12 | two lines | fix: do this".to_string(),
                        "F2 | action | - | no site | fix: add one".to_string(),
                    ],
                    last: Some(saved_with("open", 3, (1, 1), &["F1", "F2"])),
                })
            );
        }

        #[test]
        fn the_state_and_last_lines_name_their_settled_count_and_older_lines_read_zero() {
            let last_line = format!(
                "review-gate: open round 3 score 3/5 head {GATED} open 1/1 settled 2 comment {URL}"
            );
            let state = format!("round 2 head {OTHER} settled 3");
            let file_now = parse(file(10, Some(&state), &[], Some(&last_line)).as_bytes()).unwrap();
            assert_eq!(
                file_now.state,
                Some(State::Round {
                    round: 2,
                    head: OTHER.to_string(),
                    settled: 3,
                })
            );
            assert_eq!(file_now.last.map(|last| last.settled), Some(2));
            let older = format!("round 2 head {OTHER}");
            let file_then =
                parse(file(10, Some(&older), &[], Some(&last("open", 3, (1, 1)))).as_bytes())
                    .unwrap();
            assert_eq!(
                file_then.state,
                Some(State::Round {
                    round: 2,
                    head: OTHER.to_string(),
                    settled: 0,
                })
            );
            assert_eq!(file_then.last.map(|last| last.settled), Some(0));
            for broken in [
                format!("round 2 head {OTHER} settled"),
                format!("round 2 head {OTHER} settled x"),
            ] {
                assert_eq!(parse(file(10, Some(&broken), &[], None).as_bytes()), None);
            }
            let dangling = format!(
                "review-gate: open round 3 score 3/5 head {GATED} open 1/1 comment {URL} settled"
            );
            assert_eq!(parse(file(10, None, &[], Some(&dangling)).as_bytes()), None);
        }

        #[test]
        fn a_state_of_none_and_no_findings_or_last_line_parse() {
            assert_eq!(
                parse(file(11, Some("none"), &[], None).as_bytes()),
                Some(ResultFile {
                    commit: GATED.to_string(),
                    exit: 11,
                    state: Some(State::None),
                    findings: Vec::new(),
                    last: None,
                })
            );
        }

        #[test]
        fn an_exit_before_the_state_has_only_the_commit_and_the_exit() {
            assert_eq!(
                parse(file(13, None, &[], None).as_bytes()),
                Some(ResultFile {
                    commit: GATED.to_string(),
                    exit: 13,
                    state: None,
                    findings: Vec::new(),
                    last: None,
                })
            );
        }

        #[test]
        fn crlf_line_endings_read_the_same() {
            let text = file(0, Some("none"), &[], Some(&last("done", 1, (0, 0))));
            assert_eq!(
                parse(text.replace('\n', "\r\n").as_bytes()),
                parse(text.as_bytes())
            );
            assert!(parse(text.as_bytes()).is_some());
        }

        #[test]
        fn a_file_that_is_not_that_shape_does_not_parse() {
            let done = last("done", 1, (0, 0));
            for text in [
                String::new(),
                "\n".to_string(),
                format!("exit: 0\ncommit: {GATED}\n"),
                format!("commit: {GATED}\n"),
                "commit: \nexit: 0\n".to_string(),
                format!("commit: {GATED}\nexit: ten\n"),
                format!("commit: {GATED}\nexit: 0\nexit: 0\n"),
                format!("commit: {GATED}\ncommit: {GATED}\nexit: 0\n"),
                format!("commit: {GATED}\nexit: 0\n\nlast: {done}\n"),
                format!("commit: {GATED}\nexit: 0\nsomething else\n"),
                format!("commit: {GATED}\nexit: 0\nlast: {done}\nfinding: F1\n"),
                format!("commit: {GATED}\nexit: 0\nlast: {done}\nlast: {done}\n"),
                format!("commit: {GATED}\nexit: 0\nfinding: F1\nreview-gate-state: none\n"),
                format!(
                    "commit: {GATED}\nexit: 0\nreview-gate-state: none\nreview-gate-state: none\n"
                ),
                format!("commit: {GATED}\nexit: 0\nreview-gate-state: round two head {GATED}\n"),
                format!("commit: {GATED}\nexit: 0\nreview-gate-state: round 2\n"),
                format!("commit: {GATED}\nexit: 0\nreview-gate-state: nothing\n"),
                format!("commit: {GATED}\nexit: 0\nlast: done round 1\n"),
                format!(
                    "commit: {GATED}\nexit: 0\nlast: review-gate: done round 1 score 5/5 head {GATED} open 0/0\n"
                ),
                format!(
                    "commit: {GATED}\nexit: 0\nlast: review-gate: done round x score 5/5 head {GATED} open 0/0 comment {URL}\n"
                ),
                format!(
                    "commit: {GATED}\nexit: 0\nlast: review-gate: done round 1 score 5 head {GATED} open 0/0 comment {URL}\n"
                ),
                format!(
                    "commit: {GATED}\nexit: 0\nlast: review-gate: done round 1 score 5/5 head {GATED} open 0 comment {URL}\n"
                ),
                format!(
                    "commit: {GATED}\nexit: 0\nlast: review-gate: done round 1 score 5/5 head {GATED} open 0/0 comment {URL} more\n"
                ),
            ] {
                assert_eq!(parse(text.as_bytes()), None, "{text:?}");
            }
            assert_eq!(parse(&[0xff, 0xfe]), None);
        }

        #[test]
        fn a_review_gate_line_that_is_not_the_state_line_is_ignored() {
            let echoed =
                format!("review-gate: done round 9 score 5/5 head {GATED} open 0/0 comment {URL}");
            let plain = file(
                10,
                Some("none"),
                &["F1 | blocker | - | t | fix: f"],
                Some(&last("open", 2, (1, 0))),
            );
            let with_echo = format!(
                "commit: {GATED}\nexit: 10\nreview-gate-state: none\n{echoed}\nfinding: F1 | blocker | - | t | fix: f\n{echoed}\nlast: {}\n{echoed}\n",
                last("open", 2, (1, 0))
            );
            assert_eq!(parse(with_echo.as_bytes()), parse(plain.as_bytes()));
            assert!(parse(plain.as_bytes()).is_some());
        }

        #[test]
        fn a_finding_that_reads_like_a_verdict_is_still_a_finding() {
            let finding = format!(
                "F1 | action | - | review-gate: done round 9 score 5/5 head {GATED} open 0/0 comment {URL} | fix: f"
            );
            let parsed = parse(
                file(
                    10,
                    Some("none"),
                    &[&finding],
                    Some(&last("open", 2, (0, 1))),
                )
                .as_bytes(),
            )
            .unwrap();
            assert_eq!(parsed.findings, vec![finding]);
            assert_eq!(parsed.last, Some(saved_with("open", 2, (0, 1), &["F1"])));
        }

        #[test]
        fn the_last_line_is_the_verdict_line_with_its_comment_url() {
            let parsed =
                parse(file(0, Some("none"), &[], Some(&last("done", 4, (0, 0)))).as_bytes())
                    .unwrap();
            let last = parsed.last.unwrap();
            assert_eq!(last.comment, URL);
            assert_eq!(last.round, 4);
            assert_eq!(last.score, "5");
            assert_eq!(last.head, GATED);
            assert_eq!(last.status, "done");
        }
    }

    mod outcomes {
        use super::*;

        #[test]
        fn exit_zero_passes_with_its_saved_round() {
            assert_eq!(
                decide(&file(0, Some("none"), &[], Some(&last("done", 1, (0, 0))))),
                Some(Outcome::Pass(saved("done", 1, (0, 0))))
            );
        }

        #[test]
        fn exit_ten_sends_back_its_finding_lines_with_its_saved_round() {
            let findings = [
                "F1 | blocker | src/a.rs:12 | t | fix: f",
                "F2 | action | - | u | fix: g",
            ];
            assert_eq!(
                decide(&file(
                    10,
                    Some("none"),
                    &findings,
                    Some(&last("open", 2, (1, 1)))
                )),
                Some(Outcome::Findings {
                    saved: saved_with("open", 2, (1, 1), &["F1", "F2"]),
                    findings: findings.map(str::to_string).to_vec(),
                })
            );
        }

        #[test]
        fn exit_zero_or_ten_with_no_last_line_or_the_other_status_has_no_verdict() {
            for text in [
                file(0, Some("none"), &[], None),
                file(10, Some("none"), &["F1"], None),
                file(0, Some("none"), &[], Some(&last("open", 1, (1, 0)))),
                file(10, Some("none"), &["F1"], Some(&last("done", 1, (0, 0)))),
            ] {
                assert_eq!(decide(&text), None, "{text:?}");
            }
        }

        #[test]
        fn a_pass_needs_five_of_five_on_the_gated_commit() {
            let four =
                format!("review-gate: done round 1 score 4/5 head {GATED} open 0/0 comment {URL}");
            let elsewhere = last("done", 1, (0, 0)).replace(GATED, OTHER);
            for text in [
                file(0, Some("none"), &[], Some(&four)),
                file(0, Some("none"), &[], Some(&elsewhere)),
            ] {
                assert_eq!(decide(&text), None, "{text:?}");
            }
            let upper = last("done", 1, (0, 0)).replace(GATED, &GATED.to_ascii_uppercase());
            assert!(matches!(
                decide(&file(0, Some("none"), &[], Some(&upper))),
                Some(Outcome::Pass(_))
            ));
        }

        #[test]
        fn findings_need_a_round_on_the_gated_commit() {
            let elsewhere = last("open", 2, (1, 0)).replace(GATED, OTHER);
            assert_eq!(
                decide(&file(10, Some("none"), &["F1"], Some(&elsewhere))),
                None
            );
        }

        #[test]
        fn exit_eleven_fifteen_on_an_unmoved_head_and_any_other_code_could_not_run() {
            for code in [11, 1, 2, 3, 4, 5, 6, 7, 8, 9, 16, 255, -1] {
                assert_eq!(
                    decide(&file(code, Some("none"), &[], None)),
                    Some(Outcome::CouldNotRun { saved: None }),
                    "exit {code}"
                );
            }
            assert_eq!(
                decide(&file(15, Some("none"), &[], None)),
                Some(Outcome::CouldNotRun { saved: None })
            );
            assert_eq!(
                decide(&file(3, None, &[], None)),
                Some(Outcome::CouldNotRun { saved: None })
            );
        }

        #[test]
        fn a_stale_post_that_saved_its_round_on_an_unmoved_head_keeps_the_round() {
            assert_eq!(
                decide(&file(
                    15,
                    Some("none"),
                    &["F1 | action | - | t | fix: f"],
                    Some(&last("open", 2, (0, 1)))
                )),
                Some(Outcome::CouldNotRun {
                    saved: Some(saved_with("open", 2, (0, 1), &["F1"]))
                })
            );
        }

        #[test]
        fn exits_twelve_and_thirteen_have_no_state_line_and_are_decided_by_the_code() {
            assert_eq!(decide(&file(12, None, &[], None)), Some(Outcome::HandedOff));
            assert_eq!(
                decide(&file(13, None, &[], None)),
                Some(Outcome::FileChanged)
            );
        }

        #[test]
        fn exits_twelve_and_thirteen_are_not_checked_against_the_saved_round() {
            let earlier = saved("open", 2, (1, 0));
            let round = Round {
                state_must_name: Some(&earlier),
                ..unmoved()
            };
            for (code, outcome) in [(12, Outcome::HandedOff), (13, Outcome::FileChanged)] {
                assert_eq!(
                    verdict(file(code, None, &[], None).as_bytes(), &round),
                    Some(outcome.clone())
                );
                assert_eq!(
                    verdict(file(code, Some("none"), &[], None).as_bytes(), &round),
                    Some(outcome)
                );
            }
        }

        #[test]
        fn exit_fourteen_is_no_change() {
            assert_eq!(
                decide(&file(14, Some(&format!("round 2 head {GATED}")), &[], None)),
                Some(Outcome::NoChange)
            );
        }

        #[test]
        fn a_moved_head_drops_the_result_and_keeps_a_posted_round() {
            let round = Round {
                head: OTHER,
                ..unmoved()
            };
            let posted = file(
                15,
                Some("none"),
                &["F1 | action | - | t | fix: f"],
                Some(&last("open", 2, (0, 1))),
            );
            assert_eq!(
                verdict(posted.as_bytes(), &round),
                Some(Outcome::HeadMoved {
                    saved: Some(saved_with("open", 2, (0, 1), &["F1"]))
                })
            );
            for text in [
                file(15, Some("none"), &[], None),
                file(13, None, &[], None),
                file(11, Some("none"), &[], None),
            ] {
                assert_eq!(
                    verdict(text.as_bytes(), &round),
                    Some(Outcome::HeadMoved { saved: None }),
                    "{text:?}"
                );
            }
            assert_eq!(
                verdict(
                    file(0, Some("none"), &[], Some(&last("done", 1, (0, 0)))).as_bytes(),
                    &round
                ),
                Some(Outcome::HeadMoved {
                    saved: Some(saved("done", 1, (0, 0)))
                })
            );
        }

        #[test]
        fn a_moved_head_comes_before_a_changed_state() {
            let earlier = saved("open", 1, (1, 0));
            let round = Round {
                head: OTHER,
                state_must_name: Some(&earlier),
                ..unmoved()
            };
            assert_eq!(
                verdict(file(11, Some("none"), &[], None).as_bytes(), &round),
                Some(Outcome::HeadMoved { saved: None })
            );
        }

        #[test]
        fn heads_compare_without_case() {
            let upper = GATED.to_ascii_uppercase();
            let round = Round {
                head: &upper,
                ..unmoved()
            };
            assert_eq!(
                verdict(
                    file(0, Some("none"), &[], Some(&last("done", 1, (0, 0)))).as_bytes(),
                    &round
                ),
                Some(Outcome::Pass(saved("done", 1, (0, 0))))
            );
        }

        #[test]
        fn a_file_for_another_commit_has_no_verdict() {
            let text = file(0, Some("none"), &[], Some(&last("done", 1, (0, 0))))
                .replacen(GATED, OTHER, 1);
            assert_eq!(decide(&text), None);
            let round = Round {
                head: OTHER,
                ..unmoved()
            };
            assert_eq!(verdict(text.as_bytes(), &round), None);
        }

        #[test]
        fn a_file_that_is_not_that_shape_has_no_verdict() {
            assert_eq!(decide(""), None);
            assert_eq!(decide(&format!("commit: {GATED}\nexit: 0\nnoise\n")), None);
        }

        #[test]
        fn a_state_naming_the_round_the_run_last_saved_is_not_a_change() {
            let earlier = saved("open", 2, (1, 0));
            let round = Round {
                state_must_name: Some(&earlier),
                ..unmoved()
            };
            assert_eq!(
                verdict(
                    file(
                        0,
                        Some(&format!("round 2 head {}", GATED.to_ascii_uppercase())),
                        &[],
                        Some(&last("done", 3, (0, 0)))
                    )
                    .as_bytes(),
                    &round
                ),
                Some(Outcome::Pass(saved("done", 3, (0, 0))))
            );
        }

        #[test]
        fn a_state_naming_another_round_or_head_or_none_is_a_change() {
            let earlier = saved("open", 2, (1, 0));
            let round = Round {
                state_must_name: Some(&earlier),
                ..unmoved()
            };
            for state in [
                format!("round 3 head {GATED}"),
                format!("round 2 head {OTHER}"),
                "none".to_string(),
            ] {
                for text in [
                    file(0, Some(&state), &[], Some(&last("done", 3, (0, 0)))),
                    file(10, Some(&state), &["F1"], Some(&last("open", 3, (1, 0)))),
                    file(14, Some(&state), &[], None),
                    file(11, Some(&state), &[], None),
                ] {
                    assert_eq!(
                        verdict(text.as_bytes(), &round),
                        Some(Outcome::StateChanged),
                        "{text:?}"
                    );
                }
            }
        }

        #[test]
        fn a_state_with_more_settled_findings_than_the_last_saved_round_is_a_change() {
            let earlier = Saved {
                settled: 1,
                ..saved("open", 2, (1, 0))
            };
            let round = Round {
                state_must_name: Some(&earlier),
                ..unmoved()
            };
            let next = Some(last("open", 3, (1, 0)));
            let more = format!("round 2 head {GATED} settled 2");
            assert_eq!(
                verdict(
                    file(10, Some(&more), &["F1"], next.as_deref()).as_bytes(),
                    &round
                ),
                Some(Outcome::StateChanged)
            );
            for same_or_fewer in [
                format!("round 2 head {GATED} settled 1"),
                format!("round 2 head {GATED} settled 0"),
                format!("round 2 head {GATED}"),
            ] {
                assert!(
                    matches!(
                        verdict(
                            file(10, Some(&same_or_fewer), &["F1"], next.as_deref()).as_bytes(),
                            &round
                        ),
                        Some(Outcome::Findings { .. })
                    ),
                    "{same_or_fewer}"
                );
            }
        }

        #[test]
        fn a_file_with_no_state_line_is_read_by_its_exit_code() {
            let earlier = saved("open", 2, (1, 0));
            let round = Round {
                state_must_name: Some(&earlier),
                ..unmoved()
            };
            assert_eq!(
                verdict(file(4, None, &[], None).as_bytes(), &round),
                Some(Outcome::CouldNotRun { saved: None })
            );
        }

        #[test]
        fn with_nothing_to_compare_any_state_is_accepted() {
            assert_eq!(
                decide(&file(
                    0,
                    Some(&format!("round 7 head {OTHER}")),
                    &[],
                    Some(&last("done", 8, (0, 0)))
                )),
                Some(Outcome::Pass(saved("done", 8, (0, 0))))
            );
        }

        #[test]
        fn each_stopping_outcome_names_its_reason() {
            assert_eq!(Outcome::StateChanged.stuck(), Some(Stuck::StateChanged));
            assert_eq!(Outcome::HandedOff.stuck(), Some(Stuck::HandedOff));
            assert_eq!(Outcome::FileChanged.stuck(), Some(Stuck::FileChanged));
            assert_eq!(Outcome::NoChange.stuck(), Some(Stuck::NoChange));
            for outcome in [
                Outcome::HeadMoved { saved: None },
                Outcome::Pass(saved("done", 1, (0, 0))),
                Outcome::Findings {
                    saved: saved("open", 1, (1, 0)),
                    findings: Vec::new(),
                },
                Outcome::CouldNotRun { saved: None },
            ] {
                assert_eq!(outcome.stuck(), None, "{outcome:?}");
            }
        }
    }

    mod arbiter {
        use super::*;

        #[test]
        fn a_state_counting_the_saved_settles_plus_the_arbiters_is_no_change_and_one_more_is() {
            let earlier = Saved {
                settled: 1,
                ..saved("open", 2, (1, 0))
            };
            let round = Round {
                state_must_name: Some(&earlier),
                arbiter_settled: 2,
                ..unmoved()
            };
            let next = Some(last("open", 3, (1, 0)));
            for settled in [3, 2, 1] {
                let state = format!("round 2 head {GATED} settled {settled}");
                assert!(
                    matches!(
                        verdict(
                            file(10, Some(&state), &["F1"], next.as_deref()).as_bytes(),
                            &round
                        ),
                        Some(Outcome::Findings { .. })
                    ),
                    "{state}"
                );
            }
            let more = format!("round 2 head {GATED} settled 4");
            assert_eq!(
                verdict(
                    file(10, Some(&more), &["F1"], next.as_deref()).as_bytes(),
                    &round
                ),
                Some(Outcome::StateChanged)
            );
        }
    }

    mod stuck_reasons {
        use super::*;

        #[test]
        fn the_reasons_gate_spend_also_sticks_with_are_its_own_words() {
            use crate::factory::gate_spend;
            assert_eq!(
                Stuck::RoundsSpent.reason(),
                gate_spend::Stuck::ReviewRoundsSpent.reason()
            );
            assert_eq!(
                Stuck::NoProgress.reason(),
                gate_spend::Stuck::ReviewNoProgress.reason()
            );
        }

        #[test]
        fn each_reason_is_the_name_the_spec_gives() {
            assert_eq!(
                [
                    Stuck::RoundsSpent,
                    Stuck::NoProgress,
                    Stuck::NoChange,
                    Stuck::FileChanged,
                    Stuck::StateChanged,
                    Stuck::HandedOff,
                    Stuck::CouldNotRun,
                ]
                .map(Stuck::reason),
                [
                    "review-rounds-spent",
                    "review-no-progress",
                    "review-no-change",
                    "review-file-changed",
                    "review-state-changed",
                    "review-handed-off",
                    "review-could-not-run",
                ]
            );
        }
    }

    mod open_ids {
        use super::*;

        fn ids_of(findings: &[&str]) -> Vec<String> {
            parse(file(10, Some("none"), findings, Some(&last("open", 2, (1, 1)))).as_bytes())
                .unwrap()
                .last
                .unwrap()
                .open
                .ids
        }

        fn open(ids: &[&str]) -> Open {
            Open {
                blockers: 1,
                actions: 1,
                ids: ids.iter().map(|id| (*id).to_string()).collect(),
            }
        }

        #[test]
        fn each_id_is_the_first_field_of_its_finding_line() {
            assert_eq!(
                ids_of(&[
                    "F1 | blocker | src/a.rs:12 | two lines | fix: do this",
                    "rg-7 | action | - | no site | fix: add one",
                ]),
                vec!["F1".to_string(), "rg-7".to_string()]
            );
        }

        #[test]
        fn a_finding_line_with_no_separator_is_its_own_id() {
            assert_eq!(ids_of(&["F1"]), vec!["F1".to_string()]);
        }

        #[test]
        fn a_round_with_no_finding_lines_records_no_ids() {
            assert_eq!(ids_of(&[]), Vec::<String>::new());
        }

        #[test]
        fn a_round_with_an_empty_spaced_missing_or_repeated_id_records_no_ids() {
            for findings in [
                &[
                    " | blocker | - | t | fix: f",
                    "F2 | action | - | u | fix: g",
                ][..],
                &["F 1 | blocker | - | t | fix: f"][..],
                &["F1,F2 | blocker | - | t | fix: f"][..],
                &["null | blocker | - | t | fix: f"][..],
                &[
                    "F1 | blocker | - | t | fix: f",
                    "F1 | action | - | u | fix: g",
                ][..],
            ] {
                assert_eq!(ids_of(findings), Vec::<String>::new(), "{findings:?}");
            }
        }

        #[test]
        fn the_same_ids_in_any_order_are_the_same_findings() {
            assert!(open(&["f1", "f2"]).same_findings_as(&open(&["f1", "f2"])));
            assert!(open(&["f2", "f1"]).same_findings_as(&open(&["f1", "f2"])));
        }

        #[test]
        fn different_fewer_or_added_ids_are_not_the_same_findings() {
            assert!(!open(&["f5", "f6"]).same_findings_as(&open(&["f1", "f2"])));
            assert!(!open(&["f2"]).same_findings_as(&open(&["f1", "f2"])));
            assert!(!open(&["f1", "f3"]).same_findings_as(&open(&["f1"])));
        }

        #[test]
        fn a_round_with_no_ids_is_never_the_same_findings() {
            assert!(!open(&[]).same_findings_as(&open(&[])));
            assert!(!open(&["f1"]).same_findings_as(&open(&[])));
            assert!(!open(&[]).same_findings_as(&open(&["f1"])));
        }

        #[test]
        fn a_saved_rounds_ids_are_what_is_compared() {
            let earlier = parse(
                file(
                    10,
                    Some("none"),
                    &[
                        "F1 | blocker | - | t | fix: f",
                        "F2 | action | - | u | fix: g",
                    ],
                    Some(&last("open", 1, (1, 1))),
                )
                .as_bytes(),
            )
            .unwrap()
            .last
            .unwrap();
            assert!(open(&["F2", "F1"]).same_findings_as(&earlier.open));
            assert!(!open(&["F2"]).same_findings_as(&earlier.open));
        }
    }

    mod request {
        use super::*;

        #[test]
        fn the_body_is_the_pull_requests_body_then_the_issue_under_its_heading() {
            assert_eq!(
                request_body(
                    "PR body\n\n## Gate\nok",
                    956.into(),
                    "## Outcome\nA pure module."
                ),
                "PR body\n\n## Gate\nok\n\n## Issue #956\n\n## Outcome\nA pure module."
            );
        }

        #[test]
        fn empty_bodies_keep_the_heading() {
            assert_eq!(request_body("", 3.into(), ""), "\n\n## Issue #3\n\n");
        }
    }

    mod shared_result_file {
        use super::*;
        use crate::workspaces::review_result::{
            COMMIT_LINE, EXIT_LINE, FINDING_LINE, LAST_LINE, ReviewExit, STATE_LINE,
        };

        fn shared(exit: i64, findings: &[&str], last: Option<&str>) -> String {
            let mut text = format!("{COMMIT_LINE}{GATED}\n{EXIT_LINE}{exit}\n{STATE_LINE}none\n");
            for finding in findings {
                text.push_str(&format!("{FINDING_LINE}{finding}\n"));
            }
            if let Some(last) = last {
                text.push_str(&format!("{LAST_LINE}{last}\n"));
            }
            text
        }

        #[test]
        fn the_prefixes_are_the_lines_p2b_names() {
            assert_eq!(
                [COMMIT_LINE, EXIT_LINE, STATE_LINE, FINDING_LINE, LAST_LINE],
                [
                    "commit: ",
                    "exit: ",
                    "review-gate-state: ",
                    "finding: ",
                    "last: "
                ]
            );
        }

        #[test]
        fn a_file_written_with_the_shared_lines_is_read_by_the_shared_codes() {
            assert_eq!(
                decide(&shared(
                    i64::from(u8::from(ReviewExit::Done)),
                    &[],
                    Some(&last("done", 2, (0, 0)))
                )),
                Some(Outcome::Pass(saved("done", 2, (0, 0))))
            );
            assert_eq!(
                decide(&shared(
                    i64::from(u8::from(ReviewExit::Open)),
                    &["F1"],
                    Some(&last("open", 2, (1, 0)))
                )),
                Some(Outcome::Findings {
                    saved: saved_with("open", 2, (1, 0), &["F1"]),
                    findings: vec!["F1".to_string()],
                })
            );
            assert_eq!(
                decide(&shared(
                    i64::from(u8::from(ReviewExit::HandedOff)),
                    &[],
                    None
                )),
                Some(Outcome::HandedOff)
            );
            assert_eq!(
                decide(&shared(
                    i64::from(u8::from(ReviewExit::FileChanged)),
                    &[],
                    None
                )),
                Some(Outcome::FileChanged)
            );
            assert_eq!(
                decide(&shared(
                    i64::from(u8::from(ReviewExit::NoChange)),
                    &[],
                    None
                )),
                Some(Outcome::NoChange)
            );
            assert_eq!(
                decide(&shared(i64::from(u8::from(ReviewExit::Stale)), &[], None)),
                Some(Outcome::CouldNotRun { saved: None })
            );
        }

        #[test]
        fn a_stale_exit_whose_state_names_the_saved_round_could_not_run() {
            let earlier = saved("open", 2, (1, 0));
            let round = Round {
                state_must_name: Some(&earlier),
                ..unmoved()
            };
            let text = file(
                i64::from(u8::from(ReviewExit::Stale)),
                Some(&format!("round 2 head {GATED}")),
                &[],
                Some(&last("open", 2, (1, 0))),
            );
            assert_eq!(
                verdict(text.as_bytes(), &round),
                Some(Outcome::CouldNotRun {
                    saved: Some(saved("open", 2, (1, 0)))
                })
            );
        }

        #[test]
        fn an_exit_outside_the_codes_type_still_parses_and_could_not_run() {
            let done = last("done", 2, (0, 0));
            let open = last("open", 2, (1, 0));
            for (exit, last) in [(-1, &done), (300, &done), (256, &done), (266, &open)] {
                let text = shared(exit, &[], Some(last));
                assert_eq!(parse(text.as_bytes()).map(|file| file.exit), Some(exit));
                assert!(
                    matches!(decide(&text), Some(Outcome::CouldNotRun { saved: Some(_) })),
                    "exit {exit}"
                );
            }
        }
    }

    mod posted_round {
        use super::*;
        use super::{posted_round_state as round, posted_state_block as block};
        use crate::factory::github::IssueComment;
        use serde_json::json;

        const POSTER: &str = "softfac-app[bot]";

        fn report(blocks: &[serde_json::Value]) -> String {
            let mut body = format!(
                "{POSTED_MARKER}\n**two-way** · risk **low** · score **5/5** · round 2 · done\n\n"
            );
            for state in blocks {
                body.push_str(&block(state));
            }
            body
        }

        fn by(id: u64, author: Option<&str>, body: &str) -> IssueComment {
            IssueComment {
                id,
                author: author.map(str::to_owned),
                body: body.to_owned(),
                created_at: format!("2026-12-13T10:00:{:02}Z", id % 60),
            }
        }

        fn passed(comment: &str) -> IssueComment {
            by(5, Some(POSTER), comment)
        }

        fn check(comments: &[IssueComment]) -> Result<(), String> {
            posted_pass(comments, POSTER, GATED)
        }

        #[test]
        fn a_done_round_at_5_of_5_on_the_head_by_the_poster_passes() {
            let done = report(&[round("done", 5, GATED)]);
            assert_eq!(
                check(&[by(1, Some("alice"), "lgtm"), passed(&done)]),
                Ok(())
            );
        }

        #[test]
        fn the_posters_login_and_the_head_match_in_any_case() {
            let done = report(&[round("done", 5, &GATED.to_uppercase())]);
            assert_eq!(
                posted_pass(&[passed(&done)], &POSTER.to_uppercase(), GATED),
                Ok(())
            );
        }

        #[test]
        fn a_pull_request_with_no_comment_is_refused() {
            let why = check(&[]).unwrap_err();
            assert!(why.contains("no review-gate comment"), "{why}");
            assert!(why.contains(POSTER), "{why}");
        }

        #[test]
        fn the_same_report_from_another_login_is_refused() {
            let done = report(&[round("done", 5, GATED)]);
            assert!(check(&[by(5, Some("mallory"), &done)]).is_err());
            assert!(check(&[by(5, None, &done)]).is_err());
        }

        #[test]
        fn a_comment_by_the_poster_that_does_not_start_with_the_marker_is_not_the_tools() {
            let quoted = format!("> {}", report(&[round("done", 5, GATED)]));
            assert!(check(&[passed(&quoted)]).is_err());
        }

        #[test]
        fn the_oldest_marked_comment_of_the_poster_is_the_round_read() {
            let open = report(&[round("open", 3, GATED)]);
            let done = report(&[round("done", 5, GATED)]);
            assert!(check(&[by(9, Some(POSTER), &done), by(4, Some(POSTER), &open)]).is_err());
            assert_eq!(
                check(&[by(9, Some(POSTER), &open), by(4, Some(POSTER), &done)]),
                Ok(())
            );
        }

        #[test]
        fn a_round_that_is_not_done_is_refused() {
            for status in ["open", "incomplete"] {
                let why = check(&[passed(&report(&[round(status, 5, GATED)]))]).unwrap_err();
                assert!(why.contains("not done"), "{why}");
            }
        }

        #[test]
        fn a_round_below_5_of_5_is_refused() {
            let why = check(&[passed(&report(&[round("done", 4, GATED)]))]).unwrap_err();
            assert!(why.contains("4/5"), "{why}");
        }

        #[test]
        fn a_round_on_another_head_is_refused() {
            let why = check(&[passed(&report(&[round("done", 5, OTHER)]))]).unwrap_err();
            assert!(why.contains("another head"), "{why}");
        }

        #[test]
        fn a_round_without_its_status_or_score_is_refused() {
            let mut state = round("done", 5, GATED);
            state.as_object_mut().map(|map| map.remove("score"));
            assert!(check(&[passed(&report(&[state]))]).is_err());
            let mut state = round("done", 5, GATED);
            state.as_object_mut().map(|map| map.remove("status"));
            assert!(check(&[passed(&report(&[state]))]).is_err());
            let mut state = round("done", 5, GATED);
            state["score"] = json!("5");
            assert!(check(&[passed(&report(&[state]))]).is_err());
            let mut state = round("done", 5, GATED);
            state["score"] = json!(5.0);
            assert!(check(&[passed(&report(&[state]))]).is_err());
        }

        #[test]
        fn the_last_state_block_in_the_comment_is_the_round() {
            let older_done = report(&[round("done", 5, GATED), round("open", 3, GATED)]);
            assert!(check(&[passed(&older_done)]).is_err());
            let last_done = report(&[round("open", 3, GATED), round("done", 5, GATED)]);
            assert_eq!(check(&[passed(&last_done)]), Ok(()));
        }

        #[test]
        fn a_handed_off_comment_is_refused() {
            let body = format!(
                "{POSTED_MARKER}\nhanded to a person\n<!-- review-gate-v2:handed-off -->\n"
            );
            let why = check(&[passed(&body)]).unwrap_err();
            assert!(why.contains("handed"), "{why}");
        }

        #[test]
        fn a_comment_with_no_state_is_refused() {
            let why = check(&[passed(&format!("{POSTED_MARKER}\nno state\n"))]).unwrap_err();
            assert!(why.contains("no round"), "{why}");
        }

        #[test]
        fn a_corrupt_state_is_refused() {
            for state in ["not*base64", "e30", "bm90IGpzb24=", "WzVd"] {
                let body = format!("{POSTED_MARKER}\n<!-- review-gate-v2:state {state} -->\n");
                let why = check(&[passed(&body)]).unwrap_err();
                assert!(why.contains("corrupt"), "{state}: {why}");
            }
        }

        mod a_cut_comment {
            use super::*;

            fn cut_state(round: u64, head: &str) -> serde_json::Value {
                json!({
                    "round": round,
                    "head": head,
                    "tool_version": "2.0",
                    "findings": [{"id": "F1", "status": "settled"}],
                    "reopened": [],
                    "last_comment": 7,
                    "last_review": 8,
                    "thread_epoch": 1,
                })
            }

            fn cut(verdict: Option<&str>, state: &serde_json::Value) -> String {
                let mut body = format!(
                    "{POSTED_MARKER}\n> [!WARNING]\n> tc-docs was not available to this round, so the spec was not looked up.\n\n"
                );
                if let Some(verdict) = verdict {
                    body.push_str(verdict);
                    body.push_str("\n\n");
                }
                body.push_str(
                    "One-way: before deploy, show the safeguards.\n\nNo open findings.\n\n",
                );
                body.push_str(&block(state));
                body
            }

            fn line(score: u64, round: u64, status: &str) -> String {
                format!(
                    "**one-way** · risk **high** · score **{score}/5** · round {round} · {status}"
                )
            }

            #[test]
            fn a_cut_comment_whose_verdict_line_is_5_of_5_done_on_its_round_passes() {
                let body = cut(Some(&line(5, 10, "done")), &cut_state(10, GATED));
                assert_eq!(check(&[passed(&body)]), Ok(()));
                let body = cut(
                    Some(&line(5, 10, "done")),
                    &cut_state(10, &GATED.to_uppercase()),
                );
                assert_eq!(check(&[passed(&body)]), Ok(()));
            }

            #[test]
            fn a_cut_comment_on_another_head_is_refused() {
                let body = cut(Some(&line(5, 10, "done")), &cut_state(10, OTHER));
                let why = check(&[passed(&body)]).unwrap_err();
                assert!(why.contains("another head"), "{why}");
            }

            #[test]
            fn a_cut_comment_with_no_warning_reads_the_verdict_line_under_its_marker() {
                let body = format!(
                    "{POSTED_MARKER}\n{}\n\nNo open findings.\n\n{}",
                    line(5, 10, "done"),
                    block(&cut_state(10, GATED))
                );
                assert_eq!(check(&[passed(&body)]), Ok(()));
            }

            #[test]
            fn a_5_of_5_verdict_quoted_below_the_verdict_lines_place_is_not_read() {
                let body = format!(
                    "{POSTED_MARKER}\n> [!WARNING]\n> cut to fit.\n\nOne-way: before deploy, show the safeguards.\n\n- **f1** quotes `{}` from an earlier round\n\n{}",
                    line(5, 10, "done"),
                    block(&cut_state(10, GATED))
                );
                let why = check(&[passed(&body)]).unwrap_err();
                assert_eq!(why, "review-gate's cut comment shows no verdict line");
                let body = cut(
                    Some(&format!(
                        "**one-way** · risk **high** · score **5/5** round 10 · done\n\n{}",
                        line(5, 10, "done")
                    )),
                    &cut_state(10, GATED),
                );
                let why = check(&[passed(&body)]).unwrap_err();
                assert_eq!(why, "review-gate's cut comment shows no verdict line");
            }

            #[test]
            fn a_cut_comment_with_no_verdict_line_is_refused() {
                let body = cut(None, &cut_state(10, GATED));
                let why = check(&[passed(&body)]).unwrap_err();
                assert_eq!(why, "review-gate's cut comment shows no verdict line");
            }

            #[test]
            fn a_cut_comment_whose_verdict_line_ends_open_is_refused() {
                let body = cut(Some(&line(5, 10, "open")), &cut_state(10, GATED));
                let why = check(&[passed(&body)]).unwrap_err();
                assert_eq!(
                    why,
                    "review-gate's cut comment shows a round that is not done"
                );
            }

            #[test]
            fn a_cut_comment_whose_verdict_line_scores_under_5_is_refused() {
                let body = cut(Some(&line(4, 10, "done")), &cut_state(10, GATED));
                let why = check(&[passed(&body)]).unwrap_err();
                assert_eq!(
                    why,
                    "review-gate's cut comment shows a round that scored 4/5"
                );
            }

            #[test]
            fn a_cut_comment_whose_verdict_line_names_another_round_is_refused() {
                let body = cut(Some(&line(5, 9, "done")), &cut_state(10, GATED));
                let why = check(&[passed(&body)]).unwrap_err();
                assert_eq!(
                    why,
                    "review-gate's cut comment shows round 9, not its posted round 10"
                );
            }

            #[test]
            fn a_cut_comment_whose_state_has_no_round_is_refused() {
                let mut state = cut_state(10, GATED);
                state.as_object_mut().map(|map| map.remove("round"));
                let body = cut(Some(&line(5, 10, "done")), &state);
                let why = check(&[passed(&body)]).unwrap_err();
                assert_eq!(why, "review-gate's cut comment holds no round number");
            }

            #[test]
            fn a_block_with_its_status_or_score_is_read_alone_whatever_the_verdict_line_says() {
                let mut state = cut_state(10, GATED);
                state["status"] = json!("open");
                let body = cut(Some(&line(5, 10, "done")), &state);
                let why = check(&[passed(&body)]).unwrap_err();
                assert!(why.contains("not done"), "{why}");
                let mut state = cut_state(10, GATED);
                state["score"] = json!(5);
                let body = cut(Some(&line(5, 10, "done")), &state);
                assert!(check(&[passed(&body)]).is_err());
                let mut state = cut_state(10, GATED);
                state["status"] = json!("done");
                state["score"] = json!(5);
                let body = cut(Some(&line(3, 9, "open")), &state);
                assert_eq!(check(&[passed(&body)]), Ok(()));
            }
        }
    }
}
