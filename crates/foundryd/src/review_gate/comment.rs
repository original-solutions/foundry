use std::fmt::Write;

use serde::{Deserialize, Serialize};

use super::finding::{Severity, Site, State, Told};
use super::rules::{Did, How};
use super::run::Reviewed;
use super::state::{Kept, Past, RoundLine, status};
use crate::factory::arbiter::for_github;
use crate::factory::github::read::FINDING_MARKER;
use crate::factory::review::POSTED_MARKER;
use crate::factory::text::{code_span, short_sha};
use crate::review_prompts::Prompts;

const STALE: &str = "> [!WARNING]\n> The pull request moved while this review was being posted. It is about an older commit.\n";

const SHORTENED: &str = "Older detail was left out so this comment fits.\n\n";
const WORDS: usize = 4_000;
const QUOTE: usize = 300;
const BINARY: usize = 200;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Sheet {
    round: u32,
    score: u8,
    findings: Vec<Kept>,
    left: Vec<Did>,
    rounds: Vec<RoundLine>,
    ran: Vec<String>,
    off: Vec<String>,
    added: Vec<String>,
    edited: Vec<String>,
    binary: Vec<String>,
    whole: Option<String>,
    checked: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Detail {
    Full,
    Titles,
    Count,
}

impl Detail {
    pub const ALL: [Detail; 3] = [Detail::Full, Detail::Titles, Detail::Count];
}

impl Sheet {
    #[must_use]
    pub fn of(now: &Past, reviewed: &Reviewed, prompts: &Prompts) -> Sheet {
        let usual = Prompts::built_in();
        let ran = |id: &str| reviewed.personas.iter().any(|one| one.id == id);
        let mut edited: Vec<String> = prompts
            .personas
            .iter()
            .filter(|one| {
                usual
                    .personas
                    .iter()
                    .any(|known| known.id == one.id && known.prompt != one.prompt)
            })
            .map(|one| one.name.clone())
            .collect();
        if prompts.shared != usual.shared {
            edited.push("the shared rules".to_owned());
        }
        if prompts.checker != usual.checker {
            edited.push("the checker".to_owned());
        }
        Sheet {
            round: now.round,
            score: now.score.unwrap_or_default(),
            findings: now.findings.clone(),
            left: reviewed
                .did
                .iter()
                .filter(|did| did.left.is_some())
                .cloned()
                .collect(),
            rounds: now.rounds.clone(),
            ran: reviewed
                .personas
                .iter()
                .map(|one| one.name.clone())
                .collect(),
            off: prompts
                .personas
                .iter()
                .filter(|one| !ran(&one.id))
                .map(|one| one.name.clone())
                .collect(),
            added: reviewed
                .personas
                .iter()
                .filter(|one| !usual.personas.iter().any(|known| known.id == one.id))
                .map(|one| one.name.clone())
                .collect(),
            edited,
            binary: reviewed.binary.clone(),
            whole: reviewed.whole.clone(),
            checked: reviewed.checked,
        }
    }

    #[must_use]
    pub fn text(&self, detail: Detail, unthreaded: &[String]) -> String {
        let mut out = format!(
            "score **{}/5** · round {} · {}\n\n",
            self.score,
            self.round,
            status(self.score)
        );
        if detail != Detail::Full {
            out.push_str(SHORTENED);
        }
        for (severity, name) in [
            (Severity::Blocker, "Blockers"),
            (Severity::Action, "Actions"),
            (Severity::Nit, "Nits"),
        ] {
            self.open(&mut out, severity, name);
        }
        if !unthreaded.is_empty() {
            let _ = writeln!(
                out,
                "### Findings without a thread ({})\n\n{}\n",
                unthreaded.len(),
                unthreaded.join(", ")
            );
        }
        self.settled(&mut out);
        fold(
            &mut out,
            "Fixed",
            &self.rows(detail, |how| how == How::Fixed),
        );
        let left = self.rows(detail, |how| how != How::Fixed);
        if detail != Detail::Count {
            fold(&mut out, "Left out", &left);
        } else if !left.is_empty() {
            let _ = writeln!(out, "**Left out** ({})\n", left.len());
        }
        out.push_str("### Rounds\n\n");
        for line in &self.rounds {
            out.push_str("- ");
            out.push_str(&round(line));
            out.push('\n');
        }
        self.personas(&mut out);
        out
    }

    fn open(&self, out: &mut String, severity: Severity, name: &str) {
        let all: Vec<&Kept> = self
            .findings
            .iter()
            .filter(|one| {
                one.earlier.state == State::Open && one.earlier.finding.severity == severity
            })
            .collect();
        if all.is_empty() {
            return;
        }
        let _ = writeln!(out, "### {name} ({})\n", all.len());
        for one in all {
            let finding = &one.earlier.finding;
            let raised = if finding.personas.is_empty() {
                code_span(&plain(&one.class))
            } else {
                finding
                    .personas
                    .iter()
                    .map(|name| plain(name))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let _ = writeln!(
                out,
                "- **{}** · {} · {} · {raised}",
                one.earlier.id,
                clip(&finding.title, WORDS),
                severity.word(),
            );
            said(out, "Scenario", &finding.scenario, WORDS);
            said(out, "Fix", &finding.fix, WORDS);
            if !finding.sites.is_empty() {
                let _ = writeln!(out, "  - Sites: {}", sites(&finding.sites));
            }
            for Told { title, scenario } in &finding.joined {
                let told = format!("{title}: {scenario}");
                said(out, "Also told as", &told, WORDS);
            }
        }
        out.push('\n');
    }

    fn settled(&self, out: &mut String) {
        let rows: Vec<String> = self
            .findings
            .iter()
            .filter(|one| one.earlier.settled())
            .map(|one| {
                let mut row = format!(
                    "- **{}** · {} · {}\n",
                    one.earlier.id,
                    clip(&one.earlier.finding.title, WORDS),
                    one.earlier.finding.severity.word()
                );
                said(&mut row, "Settled", &one.reason, WORDS);
                row
            })
            .collect();
        fold(out, "Settled", &rows);
    }

    fn rows(&self, detail: Detail, which: fn(How) -> bool) -> Vec<String> {
        self.left
            .iter()
            .filter_map(|did| {
                let left = did.left.as_ref().filter(|left| which(left.how))?;
                let what = match left.how {
                    How::Fixed => "fixed",
                    How::Dropped => "dropped",
                    How::Lowered => "lowered",
                    How::Joined => "joined",
                };
                let mut row = format!(
                    "- **{}** · {}",
                    plain(&did.id),
                    clip(&did.finding.title, WORDS)
                );
                if detail != Detail::Full {
                    let _ = write!(row, " · {}", did.finding.severity.word());
                }
                let _ = write!(row, " · {what}");
                if !left.into.is_empty() {
                    let word = if left.how == How::Joined { "to" } else { "as" };
                    let _ = write!(row, " {word} {}", plain(&left.into));
                }
                row.push('\n');
                if detail == Detail::Full {
                    said(&mut row, "Reason", &left.why, WORDS);
                    for quote in &left.quotes {
                        let gone = if quote.removed { " (removed)" } else { "" };
                        let _ = writeln!(
                            row,
                            "  - Quote: {} at {}{gone}",
                            code_span(&clip(&quote.quote, QUOTE)),
                            code_span(&plain(&quote.at))
                        );
                    }
                }
                Some(row)
            })
            .collect()
    }

    fn personas(&self, out: &mut String) {
        out.push_str("\n### Personas\n\n");
        let names = |out: &mut String, what: &str, names: &[String]| {
            if !names.is_empty() {
                let names: Vec<String> = names.iter().map(|name| plain(name)).collect();
                let _ = writeln!(out, "- {what}: {}", names.join(", "));
            }
        };
        names(out, "Ran", &self.ran);
        names(out, "Switched off", &self.off);
        names(out, "Added", &self.added);
        names(out, "Edited prompts", &self.edited);
        if !self.checked {
            out.push_str("- The checker had nothing to check.\n");
        }
        if let Some(why) = &self.whole {
            said(out, "The whole change was read", why, WORDS);
        }
        if !self.binary.is_empty() {
            let names: Vec<String> = self
                .binary
                .iter()
                .take(BINARY)
                .map(|name| code_span(&plain(name)))
                .collect();
            let _ = writeln!(
                out,
                "\n### Binary files, not reviewed ({})\n\n{}",
                self.binary.len(),
                names.join(", ")
            );
        }
    }
}

fn fold(out: &mut String, name: &str, rows: &[String]) {
    if rows.is_empty() {
        return;
    }
    let _ = writeln!(
        out,
        "<details>\n<summary><b>{name}</b> ({})</summary>\n\n{}\n</details>\n",
        rows.len(),
        rows.concat()
    );
}

fn round(line: &RoundLine) -> String {
    let mut text = format!("Round {}", line.round);
    match line.score {
        Some(score) => {
            let _ = write!(text, " · {score}/5");
        }
        None => text.push_str(" · not recorded"),
    }
    if let (Some(found), Some(fixed)) = (line.found, line.fixed) {
        let _ = write!(text, " · {found} found · {fixed} fixed");
    }
    text
}

fn said(out: &mut String, label: &str, text: &str, max: usize) {
    if !text.trim().is_empty() {
        let _ = writeln!(out, "  - {label}: {}", clip(text, max));
    }
}

fn sites(sites: &[Site]) -> String {
    sites
        .iter()
        .map(|site| code_span(&plain(&site.to_string())))
        .collect::<Vec<_>>()
        .join(", ")
}

fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    let mut kept: String = text.chars().take(max).collect();
    if kept.len() < text.len() {
        kept.push('…');
    }
    plain(&kept)
}

#[must_use]
pub fn plain(text: &str) -> String {
    let text = for_github(text);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.trim().chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == '<'
            && chars
                .peek()
                .is_some_and(|next| next.is_alphabetic() || matches!(next, '/' | '!' | '?'))
        {
            out.push('\u{200b}');
        }
    }
    out
}

#[must_use]
pub fn stale(body: &str) -> Option<String> {
    let rest = body.strip_prefix(POSTED_MARKER)?.trim_start();
    (!rest.starts_with(STALE)).then(|| format!("{POSTED_MARKER}\n{STALE}\n{rest}"))
}

#[must_use]
pub fn thread_marker(epoch: &str, id: &str) -> String {
    format!("{FINDING_MARKER}{epoch} {id} -->")
}

#[must_use]
pub fn thread(one: &Kept) -> String {
    const MOST: usize = 10_000;
    let finding = &one.earlier.finding;
    let mut text = format!(
        "**{}** · {}\n\nScenario: {}",
        clip(&finding.title, MOST),
        finding.severity.word(),
        clip(&finding.scenario, MOST)
    );
    if !finding.fix.trim().is_empty() {
        let _ = write!(text, "\n\nFix: {}", clip(&finding.fix, MOST));
    }
    if finding.sites.len() > 1 {
        let _ = write!(text, "\n\nSites: {}", sites(&finding.sites));
    }
    for told in &finding.joined {
        let told = format!("{}: {}", told.title, told.scenario);
        let _ = write!(text, "\n\nAlso told as: {}", clip(&told, MOST));
    }
    text
}

#[must_use]
pub fn closing(one: &Kept, head: &str, into: Option<&str>) -> Option<String> {
    match (one.earlier.state, into) {
        (State::Open, _) => None,
        (State::Fixed, Some(into)) => Some(format!("settled: joined to {into}")),
        (State::Fixed, None) => Some(format!("fixed in {}", short_sha(head))),
        (State::Settled, _) => Some(format!("settled: {}", clip(&one.reason, 2_000))),
    }
}
