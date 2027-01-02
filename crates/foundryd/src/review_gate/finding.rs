use std::collections::BTreeSet;
use std::fmt;
use std::path::{Component, Path};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Nit,
    Action,
    Blocker,
}

impl Severity {
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Severity::Nit => "nit",
            Severity::Action => "action",
            Severity::Blocker => "blocker",
        }
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Site {
    pub path: String,
    pub first: u32,
    pub last: u32,
}

impl Site {
    #[must_use]
    pub fn parse(text: &str) -> Option<Site> {
        let (path, lines) = text.trim().rsplit_once(':')?;
        let (first, last) = match lines.split_once('-') {
            Some((first, last)) => (line(first)?, line(last)?),
            None => (line(lines)?, line(lines)?),
        };
        (inside(path) && first <= last).then(|| Site {
            path: path.to_owned(),
            first,
            last,
        })
    }

    #[must_use]
    pub fn meets(&self, other: &Site) -> bool {
        self.path == other.path && self.first <= other.last && other.first <= self.last
    }
}

fn line(text: &str) -> Option<u32> {
    text.bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| text.parse().ok())
        .flatten()
        .filter(|line| *line > 0)
}

fn inside(path: &str) -> bool {
    !path.is_empty()
        && !path.chars().any(char::is_control)
        && !path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

impl fmt::Display for Site {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{}:{}", self.path, self.first)?;
        if self.last > self.first {
            write!(out, "-{}", self.last)?;
        }
        Ok(())
    }
}

impl Serialize for Site {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Site {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Site, D::Error> {
        let text = String::deserialize(from)?;
        Site::parse(&text).ok_or_else(|| {
            serde::de::Error::custom(format!("{text:?} is not a file in the repo and a line"))
        })
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Told {
    pub title: String,
    pub scenario: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Finding {
    pub title: String,
    pub scenario: String,
    pub severity: Severity,
    #[serde(default)]
    pub fix: String,
    pub sites: Vec<Site>,
    #[serde(default)]
    pub evidence: String,
    #[serde(default)]
    pub ruled_out: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub personas: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joined: Vec<Told>,
}

impl Finding {
    pub fn whole(&self) -> Result<(), String> {
        if self.title.trim().is_empty() {
            return Err("a finding has no title".to_owned());
        }
        if self.scenario.trim().is_empty() {
            return Err(format!("the finding {:?} has no scenario", self.title));
        }
        if self.sites.is_empty() {
            return Err(format!("the finding {:?} has no site", self.title));
        }
        Ok(())
    }

    #[must_use]
    pub fn told(&self) -> Vec<Told> {
        if self.joined.is_empty() {
            vec![Told {
                title: self.title.clone(),
                scenario: self.scenario.clone(),
            }]
        } else {
            self.joined.clone()
        }
    }

    pub(crate) fn absorb(&mut self, other: &Finding) {
        let mut told = self.told();
        for one in other.told() {
            if !told.contains(&one) {
                told.push(one);
            }
        }
        told.retain(|one| !one.scenario.trim().is_empty());
        if self.scenario.trim().is_empty() {
            self.scenario.clone_from(&other.scenario);
            self.fix.clone_from(&other.fix);
        }
        self.joined = if told.len() > 1 { told } else { Vec::new() };
        self.severity = self.severity.max(other.severity);
        add_all(&mut self.sites, &other.sites);
        add_all(&mut self.personas, &other.personas);
    }
}

pub(crate) fn add_all<T: Clone + Ord>(to: &mut Vec<T>, more: &[T]) {
    let mut held: BTreeSet<T> = to.iter().cloned().collect();
    for one in more {
        if held.insert(one.clone()) {
            to.push(one.clone());
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Open,
    Fixed,
    Settled,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Earlier {
    pub id: String,
    pub state: State,
    #[serde(flatten)]
    pub finding: Finding,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<Site>,
}

impl Earlier {
    #[must_use]
    pub fn number(&self) -> Option<u32> {
        number(&self.id)
    }

    #[must_use]
    pub fn settled(&self) -> bool {
        self.state == State::Settled && self.changed.is_empty()
    }
}

#[must_use]
pub fn number(id: &str) -> Option<u32> {
    line(id.strip_prefix('f')?).filter(|number| id == format!("f{number}"))
}

pub fn known(earlier: &[Earlier]) -> Result<(), String> {
    ids_hold(earlier)?;
    for one in earlier {
        one.finding
            .whole()
            .map_err(|why| format!("{}: {why}", one.id))?;
    }
    Ok(())
}

pub(crate) fn ids_hold(earlier: &[Earlier]) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for one in earlier {
        if one.number().is_none() {
            return Err(format!("{:?} is not the id of a finding", one.id));
        }
        if !seen.insert(&one.id) {
            return Err(format!("the finding {} is given twice", one.id));
        }
    }
    Ok(())
}
