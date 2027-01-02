use foundry_proto::director_thread::CouncilAbsent;
use foundry_proto::factory::RunId;
use foundry_proto::settings::CouncilLens;

use super::merge_rule::{
    CheckState, Condition, MergeFacts, Mergeable, NOT_MERGED, conditions, diff_facts, fail,
    line_total,
};
use super::ready::ran_line_for_github;
use super::record::Held;
use super::{Risk, Site, TEXT_LIMIT, Win, cut};
use crate::factory::arbiter::for_github;
use crate::factory::ledger::steps::CouncilSeatEnd;
pub(super) use crate::factory::text::short_sha;
use crate::factory::worker::CouncilSeatStart;

fn site_text(site: &Site) -> String {
    match site {
        Site::None => "-".to_owned(),
        Site::At { path, line } => format!("{path}:{line}"),
    }
}

pub fn finding_line(held: &Held) -> String {
    format!("{} | {} | {}", held.id, site_text(&held.site), held.text)
}

pub fn marker(run: &RunId, review: u32, head: &str) -> String {
    format!(
        "<!-- foundry-council {}-{} r{review} {head} -->",
        run.issue(),
        run.attempt()
    )
}

pub(super) const RECORD_LIMIT: usize = 50_000;
pub(super) const TEXT_STEP: usize = 20;
pub(super) const TEXT_IS_CUT: &str = "The findings' text is cut to fit this comment.";
pub(super) const ONLY_IDS: &str = "The findings' places and text are left out to fit this comment.";

pub struct Posted<'a> {
    pub repo: &'a str,
    pub review: u32,
    pub head: &'a str,
    pub base: &'a str,
    pub seats: &'a [CouncilSeatEnd],
    pub started: &'a [CouncilSeatStart],
    pub missing: &'a [CouncilAbsent],
    pub open: &'a [&'a Held],
    pub passed: bool,
}

fn shown(text: &str, hide: &dyn Fn(&str) -> String) -> String {
    for_github(&cut(&hide(text))).replace(['\r', '\n'], " ")
}

pub fn seat_labels(started: &[CouncilSeatStart], name: &dyn Fn(&str) -> String) -> Vec<String> {
    let lenses: Vec<CouncilLens> = started.iter().map(|seat| seat.lens).collect();
    CouncilLens::labels(&lenses)
        .into_iter()
        .zip(started)
        .map(|(label, seat)| match &seat.added {
            Some(added) => label.replacen(seat.lens.as_str(), &name(&added.name), 1),
            None => label,
        })
        .collect()
}

pub(super) fn seat_lines(
    text: &mut String,
    seats: &[CouncilSeatEnd],
    started: &[CouncilSeatStart],
    hide: &dyn Fn(&str) -> String,
) {
    let ended: Vec<CouncilLens> = seats.iter().map(|seat| seat.lens).collect();
    let labels = if started
        .iter()
        .map(|seat| seat.lens)
        .eq(ended.iter().copied())
    {
        seat_labels(started, &|name| shown(name, hide))
    } else {
        CouncilLens::labels(&ended)
    };
    for (seat, label) in seats.iter().zip(labels) {
        text.push_str(&format!(
            "\n- {label} (model {}): COUNCIL-READY {}, WIN {}, RISK {}",
            shown(&seat.model, hide),
            if seat.ready { "yes" } else { "no" },
            seat.win.map_or("not given", Win::as_str),
            seat.risk.map_or("not given", Risk::as_str),
        ));
    }
}

fn open_lines(text: &mut String, open: &[&Held], hide: &dyn Fn(&str) -> String) {
    if open.is_empty() {
        text.push_str("No open findings.");
        return;
    }
    text.push_str("Open findings:\n");
    let room = RECORD_LIMIT.saturating_sub(text.len());
    let findings: Vec<(String, String)> = open
        .iter()
        .map(|held| {
            let place = shown(&site_text(&held.site), hide);
            (format!("\n- {} | {place}", held.id), cut(&hide(&held.text)))
        })
        .collect();
    let lines_of = |limit: usize| -> String {
        let line = |(head, words): &(String, String)| {
            let words: String = words.chars().take(limit).collect();
            format!("{head} | {}", for_github(&words).replace(['\r', '\n'], " "))
        };
        findings.iter().map(line).collect()
    };
    let fitting = (0..=TEXT_LIMIT)
        .rev()
        .step_by(TEXT_STEP)
        .map(|limit| (limit, lines_of(limit)))
        .find(|(_, lines)| lines.len() <= room);
    if let Some((limit, lines)) = fitting {
        text.push_str(&lines);
        if limit < TEXT_LIMIT {
            text.push_str(&format!("\n\n{TEXT_IS_CUT}"));
        }
        return;
    }
    for (at, held) in open.iter().enumerate() {
        let line = format!("\n- {}", held.id);
        if text.len() + line.len() > RECORD_LIMIT {
            text.push_str(&format!("\n- and {} more", open.len() - at));
            break;
        }
        text.push_str(&line);
    }
    text.push_str(&format!("\n\n{ONLY_IDS}"));
}

fn missing_line(text: &mut String, started: &[CouncilSeatStart], missing: &[CouncilAbsent]) {
    if let Some(line) = ran_line_for_github(started.len(), missing, "seats") {
        text.push_str(&format!("\n\n{line}"));
    }
}

pub fn record_text(posted: &Posted<'_>, hide: &dyn Fn(&str) -> String) -> String {
    let commit = |sha: &str| {
        format!(
            "[{}]({})",
            short_sha(sha),
            crate::factory::commit_url(posted.repo, sha)
        )
    };
    let mut text = format!(
        "**Council review {}** of commit {}, against base commit {}.\n",
        posted.review,
        commit(posted.head),
        commit(posted.base)
    );
    seat_lines(&mut text, posted.seats, posted.started, hide);
    missing_line(&mut text, posted.started, posted.missing);
    text.push_str("\n\n");
    open_lines(&mut text, posted.open, hide);
    text.push_str(match (posted.passed, posted.open.is_empty()) {
        (true, _) => "\n\nOutcome: the council passed this commit.",
        (false, true) => "\n\nOutcome: the council did not pass this commit.",
        (false, false) => "\n\nOutcome: the council found open findings.",
    });
    text
}

pub const SHADOW_HEADING: &str = "Shadow council: decides nothing";
const WOULD_MERGE: &str = "Would merge with review: council and autonomy: merge:";
const COUNTED_BY_THE_SHADOW: [usize; 6] = [1, 2, 4, 5, 6, 7];
const DID_NOT_PASS: &str = "the council did not pass this commit.";
const UNREAD: &str = "could not be read";
pub(in crate::factory) const RUNS_BRANCH_GONE: &str =
    "not known, because the pull request's branch was deleted";

pub fn merged_marker(run: &RunId, sha: &str) -> String {
    format!(
        "<!-- foundry-merged {}-{} {sha} -->",
        run.issue(),
        run.attempt()
    )
}

pub fn merged_text(sha: &str) -> String {
    format!("The factory merged this pull request as {sha}. To undo it, run `git revert {sha}`.")
}

pub fn shadow_marker(run: &RunId, k: u32, head: &str) -> String {
    format!(
        "<!-- foundry-council-shadow {}-{} s{k} {head} -->",
        run.issue(),
        run.attempt()
    )
}

pub fn shadow_incomplete_text(reason: &str, hide: &dyn Fn(&str) -> String) -> String {
    format!(
        "{SHADOW_HEADING}\nThis shadow review could not run: {}.",
        shown(reason, hide).trim_end_matches('.')
    )
}

pub fn shadow_text(
    facts: &MergeFacts,
    seats: &[CouncilSeatEnd],
    started: &[CouncilSeatStart],
    missing: &[CouncilAbsent],
    open: &[&Held],
    hide: &dyn Fn(&str) -> String,
) -> String {
    let passed = !seats.is_empty() && seats.iter().all(|seat| seat.ready) && open.is_empty();
    let mut text = format!(
        "{SHADOW_HEADING}\n{}\n{WOULD_MERGE} {}\nAs they stood:\n{}",
        shadow_line_count(facts.diff_facts.as_deref()),
        would_merge(facts, passed, hide),
        as_they_stood(facts, hide)
    );
    shadow_seats_and_findings(&mut text, seats, started, missing, open, hide);
    text
}

pub fn shadow_text_while_queued(
    raw_diff_facts: Option<&[u8]>,
    seats: &[CouncilSeatEnd],
    started: &[CouncilSeatStart],
    missing: &[CouncilAbsent],
    open: &[&Held],
    hide: &dyn Fn(&str) -> String,
) -> String {
    let mut text = format!("{SHADOW_HEADING}\n{}", shadow_line_count(raw_diff_facts));
    shadow_seats_and_findings(&mut text, seats, started, missing, open, hide);
    text
}

fn shadow_line_count(raw_diff_facts: Option<&[u8]>) -> String {
    match raw_diff_facts.and_then(|raw| diff_facts(raw).ok()) {
        Some(files) => format!("This change is {} lines.", line_total(&files)),
        None => "This change's line count could not be read.".to_owned(),
    }
}

fn shadow_seats_and_findings(
    text: &mut String,
    seats: &[CouncilSeatEnd],
    started: &[CouncilSeatStart],
    missing: &[CouncilAbsent],
    open: &[&Held],
    hide: &dyn Fn(&str) -> String,
) {
    text.push_str("\n\nThe seats:\n");
    seat_lines(text, seats, started, hide);
    missing_line(text, started, missing);
    text.push_str("\n\n");
    open_lines(text, open, hide);
}

fn would_merge(facts: &MergeFacts, passed: bool, hide: &dyn Fn(&str) -> String) -> String {
    let marked_ready = MergeFacts {
        draft: Some(false),
        ..facts.clone()
    };
    let mut all = conditions(&marked_ready);
    if !passed {
        all[0] = fail(DID_NOT_PASS);
    }
    let failing: Vec<String> = COUNTED_BY_THE_SHADOW
        .iter()
        .filter_map(|n| match &all[n - 1] {
            Condition::Fails(words) => Some(hide(words.strip_prefix(NOT_MERGED).unwrap_or(words))),
            Condition::Holds | Condition::Waits(_) => None,
        })
        .collect();
    if failing.is_empty() {
        "yes.".to_owned()
    } else {
        format!("no. {}", failing.join(" "))
    }
}

fn as_they_stood(facts: &MergeFacts, hide: &dyn Fn(&str) -> String) -> String {
    let stood = |value: Option<bool>, yes: &'static str, no: &'static str| match value {
        Some(true) => yes,
        Some(false) => no,
        None => UNREAD,
    };
    let count = |value: Option<u32>| value.map_or_else(|| UNREAD.to_owned(), |n| n.to_string());
    let all = conditions(facts);
    let told = |n: usize| match &all[n - 1] {
        Condition::Holds => "It holds.".to_owned(),
        Condition::Fails(words) => format!(
            "It fails: {}",
            hide(words.strip_prefix(NOT_MERGED).unwrap_or(words))
        ),
        Condition::Waits(wait) => format!("It waits for {}.", hide(wait)),
    };
    let (checks, runs) = if facts.ci_attempt == Some(false) {
        (String::new(), String::new())
    } else {
        (
            format!(" Required checks: {}.", checks_as_they_stood(facts, hide)),
            format!(
                " The checks' workflow runs: {}.",
                runs_as_they_stood(facts, hide)
            ),
        )
    };
    let mergeable = match facts.mergeable {
        Some(Mergeable::Clean) => "yes",
        Some(Mergeable::Conflicting) => "no, it conflicts",
        Some(Mergeable::Unknown { .. }) => "GitHub has not said",
        None => UNREAD,
    };
    [
        format!(
            "- 3. Gated in CI: {}.{checks} Built on Vims: {}.{runs} {}",
            stood(facts.ci_attempt, "yes", "no"),
            stood(facts.built_on_vims, "yes", "no"),
            told(3),
        ),
        format!(
            "- 8. The default branch is still the reviewed base: {}. Its rulesets require checks \
             and up-to-date branches: {}. Whether the merging login can bypass them: {}. {}",
            stood(facts.base_is_tip, "yes", "no"),
            stood(facts.rules_require_checks_and_up_to_date, "yes", "no"),
            bypass_as_it_stood(facts, hide),
            told(8),
        ),
        format!("- 9. Mergeable: {mergeable}."),
        format!(
            "- 10. Unresolved review threads: {}. Reviews that request changes: {}. {}",
            count(facts.unresolved_threads),
            count(facts.changes_requested),
            told(10),
        ),
        format!(
            "- 11. The factory pause: {}. The project's Factory switch: {}. The pause on this \
             machine: {}.",
            stood(facts.factory_paused, "on", "off"),
            stood(facts.factory_switch_on, "on", "off"),
            stood(facts.coordinator_paused, "on", "off"),
        ),
        format!(
            "- 12. Acceptance criteria that need a person: {}. {}",
            count(facts.needs_person),
            told(12),
        ),
    ]
    .join("\n")
}

fn runs_as_they_stood(facts: &MergeFacts, hide: &dyn Fn(&str) -> String) -> String {
    let Some(checks) = &facts.checks else {
        return UNREAD.to_owned();
    };
    if checks.is_empty() {
        return "none is set".to_owned();
    }
    if checks.iter().any(|check| check.branch_gone) {
        return RUNS_BRANCH_GONE.to_owned();
    }
    let others: Vec<String> = checks
        .iter()
        .filter(|check| !check.bound)
        .map(|check| shown(&check.name, hide))
        .collect();
    if others.is_empty() {
        "all from this pull request".to_owned()
    } else {
        format!("not from this pull request for {}", others.join(", "))
    }
}

fn bypass_as_it_stood(facts: &MergeFacts, hide: &dyn Fn(&str) -> String) -> String {
    let Some(rulesets) = &facts.rulesets else {
        return UNREAD.to_owned();
    };
    if rulesets.is_empty() {
        return "there is no ruleset".to_owned();
    }
    let told: Vec<String> = rulesets
        .iter()
        .map(|ruleset| {
            let says = ruleset
                .current_user_can_bypass
                .as_deref()
                .unwrap_or("does not say");
            format!("{} {}", shown(&ruleset.name, hide), shown(says, hide))
        })
        .collect();
    told.join(", ")
}

fn checks_as_they_stood(facts: &MergeFacts, hide: &dyn Fn(&str) -> String) -> String {
    let Some(checks) = &facts.checks else {
        return UNREAD.to_owned();
    };
    if checks.is_empty() {
        return "none is set".to_owned();
    }
    let told: Vec<String> = checks
        .iter()
        .map(|check| {
            let state = match check.state {
                Some(CheckState::Green) => "passed",
                Some(CheckState::Pending { .. }) => "pending",
                Some(CheckState::Red) => "failed",
                None => "not reported",
            };
            format!("{} {state}", shown(&check.name, hide))
        })
        .collect();
    told.join(", ")
}
