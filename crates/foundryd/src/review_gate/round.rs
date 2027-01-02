use serde::Serialize;

use super::finding::{Site, State};
use super::state::{Kept, Past, status};

#[derive(Serialize)]
struct Round<'a> {
    round: u32,
    head: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    score: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    comment: Option<&'a str>,
    findings: Vec<Finding<'a>>,
}

#[derive(Serialize)]
struct Finding<'a> {
    id: &'a str,
    severity: &'static str,
    status: &'static str,
    title: &'a str,
    fix: &'a str,
    sites: Vec<At<'a>>,
}

#[derive(Serialize)]
struct At<'a> {
    file: &'a str,
    line: u32,
}

impl<'a> At<'a> {
    fn of(site: &'a Site) -> At<'a> {
        At {
            file: &site.path,
            line: site.first,
        }
    }
}

impl<'a> Finding<'a> {
    fn of(kept: &'a Kept) -> Finding<'a> {
        let finding = &kept.earlier.finding;
        Finding {
            id: &kept.earlier.id,
            severity: finding.severity.word(),
            status: match kept.earlier.state {
                State::Open => "open",
                State::Fixed => "fixed",
                State::Settled => "settled",
            },
            title: &finding.title,
            fix: &finding.fix,
            sites: finding.sites.iter().map(At::of).collect(),
        }
    }
}

#[must_use]
pub fn as_program_prints(past: &Past, comment: Option<&str>) -> Vec<u8> {
    if past.round == 0 {
        return Vec::new();
    }
    let round = Round {
        round: past.round,
        head: &past.head,
        score: past.score,
        status: past.score.map(status),
        comment,
        findings: past.findings.iter().map(Finding::of).collect(),
    };
    serde_json::to_vec(&round).unwrap_or_default()
}
