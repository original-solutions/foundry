use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::finding::{Earlier, Finding, Severity, Site, State};
use super::mark::Mark;

#[derive(Deserialize)]
struct Findings {
    findings: Vec<Finding>,
}

pub fn persona_answer(mark: &Mark, text: &str) -> Result<Vec<Finding>, String> {
    let Findings { mut findings } = read(mark, text)?;
    for finding in &mut findings {
        finding.whole()?;
        finding.personas.clear();
        finding.joined.clear();
        let texts = [
            &finding.title,
            &finding.scenario,
            &finding.fix,
            &finding.evidence,
            &finding.ruled_out,
        ];
        let sites = finding.sites.iter().map(|site| &site.path);
        if texts.into_iter().chain(sites).any(|text| mark.is_in(text)) {
            return Err("the mark is inside a finding".to_owned());
        }
    }
    Ok(findings)
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct Keep {
    pub from: Vec<String>,
    #[serde(flatten)]
    pub finding: Finding,
    #[serde(default)]
    pub quote: String,
    #[serde(default)]
    pub at: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct Drop {
    pub id: String,
    #[serde(default)]
    pub why: String,
    #[serde(default)]
    pub quote: String,
    #[serde(default)]
    pub at: String,
    #[serde(default)]
    pub settled: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Open,
    Fixed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Quote {
    pub quote: String,
    pub at: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct Again {
    pub id: String,
    pub status: Status,
    #[serde(default)]
    pub also: Vec<String>,
    #[serde(default)]
    pub sites: Vec<Site>,
    #[serde(default)]
    pub why: String,
    #[serde(default)]
    pub quotes: Vec<Quote>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
pub struct Checked {
    pub keep: Vec<Keep>,
    pub drop: Vec<Drop>,
    pub open: Vec<Again>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct New {
    pub id: String,
    pub finding: Finding,
}

pub fn checker_answer(
    mark: &Mark,
    text: &str,
    new: &[New],
    earlier: &[Earlier],
) -> Result<Checked, String> {
    let checked: Checked = read(mark, text)?;
    hold(&checked, new, earlier)?;
    Ok(checked)
}

fn hold(checked: &Checked, new: &[New], earlier: &[Earlier]) -> Result<(), String> {
    let is_new = |id: &str| new.iter().any(|one| one.id == id);
    let before = |id: &str| earlier.iter().find(|one| one.id == id);
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut once = |id: &str| -> Result<(), String> {
        let held = new
            .iter()
            .map(|one| one.id.as_str())
            .chain(earlier.iter().map(|one| one.id.as_str()))
            .find(|held| *held == id)
            .ok_or_else(|| format!("{id:?} is not a finding it was given"))?;
        if seen.insert(held) {
            Ok(())
        } else {
            Err(format!("{id} is given twice"))
        }
    };
    for keep in &checked.keep {
        keep.finding.whole()?;
        if keep.from.is_empty() {
            return Err(format!(
                "{:?} comes from no finding it was given",
                keep.finding.title
            ));
        }
        for id in &keep.from {
            once(id)?;
            if !is_new(id) {
                return Err(format!("{id} is not new, so it belongs under \"open\""));
            }
        }
    }
    for drop in &checked.drop {
        once(&drop.id)?;
        if !is_new(&drop.id) {
            return Err(format!("{} is not new, so it cannot be dropped", drop.id));
        }
    }
    for again in &checked.open {
        if is_new(&again.id) {
            return Err(format!(
                "{} is new, so it belongs under \"keep\" or \"drop\", or in \"also\"",
                again.id
            ));
        }
        let mut raised = false;
        for id in std::iter::once(&again.id).chain(&again.also) {
            once(id)?;
            match before(id) {
                None => raised = true,
                Some(one) if one.settled() => {
                    return Err(format!("{id} is settled, so it is not open"));
                }
                Some(one) => raised |= one.state == State::Open,
            }
        }
        if !raised {
            return Err(format!(
                "{} is not open, and no new finding is joined to it",
                again.id
            ));
        }
    }
    new.iter()
        .map(|one| one.id.as_str())
        .chain(
            earlier
                .iter()
                .filter(|one| one.state == State::Open)
                .map(|one| one.id.as_str()),
        )
        .find(|id| !seen.contains(id))
        .map_or(Ok(()), |id| Err(format!("{id} is left out")))
}

fn read<T: for<'de> Deserialize<'de>>(mark: &Mark, text: &str) -> Result<T, String> {
    let (opening, closing) = (format!("<answer-{mark}>"), format!("</answer-{mark}>"));
    let before = text
        .trim_end()
        .strip_suffix(&closing)
        .ok_or_else(|| format!("it does not end with {closing}"))?;
    let (_, body) = before
        .rsplit_once(&opening)
        .ok_or_else(|| format!("it has no {opening}"))?;
    if mark.is_in(body) {
        return Err("the mark is inside the answer".to_owned());
    }
    serde_json::from_str(body.trim()).map_err(|error| format!("its JSON cannot be read: {error}"))
}

#[must_use]
pub fn lowers(from: Severity, to: Severity) -> bool {
    from == Severity::Blocker && to == Severity::Action
}
