use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::answer::{Again, Checked, Drop, Keep, New, Quote, Status, lowers};
use super::finding::{Earlier, Finding, State, add_all};
use super::quote::{Takes, Texts, path_of};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Held {
    pub id: String,
    #[serde(flatten)]
    pub finding: Finding,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Did {
    pub id: String,
    pub finding: Finding,
    pub did: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Left>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    Fixed,
    Dropped,
    Lowered,
    Joined,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Left {
    pub how: How,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub into: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quotes: Vec<Quote>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Outcome {
    pub open: Vec<Held>,
    pub fixed: Vec<Held>,
    pub did: Vec<Did>,
}

#[must_use]
pub fn wanted(checked: &Checked) -> BTreeSet<String> {
    let places = checked
        .keep
        .iter()
        .map(|keep| &keep.at)
        .chain(checked.drop.iter().map(|drop| &drop.at))
        .chain(
            checked
                .open
                .iter()
                .flat_map(|again| again.quotes.iter().map(|quote| &quote.at)),
        );
    places.filter_map(|at| path_of(at)).collect()
}

#[must_use]
pub fn settle(checked: &Checked, new: &[New], earlier: &[Earlier], texts: &Texts) -> Outcome {
    let mut ruling = Ruling {
        new,
        earlier,
        texts,
        fresh: Vec::new(),
        outcome: Outcome::default(),
    };
    for again in &checked.open {
        ruling.again(again);
    }
    for keep in &checked.keep {
        ruling.keep(keep);
    }
    for drop in &checked.drop {
        ruling.drop(drop);
    }
    ruling.end()
}

struct Fresh {
    place: usize,
    finding: Finding,
    from: Vec<(New, Option<String>)>,
    lowered: Option<Left>,
}

struct Ruling<'a> {
    new: &'a [New],
    earlier: &'a [Earlier],
    texts: &'a Texts,
    fresh: Vec<Fresh>,
    outcome: Outcome,
}

impl Ruling<'_> {
    fn new_ones(&self, ids: &[String]) -> Vec<New> {
        self.new
            .iter()
            .filter(|one| ids.contains(&one.id))
            .cloned()
            .collect()
    }

    fn did(&mut self, id: &str, finding: &Finding, did: String, left: Option<Left>) {
        self.outcome.did.push(Did {
            id: id.to_owned(),
            finding: finding.clone(),
            did,
            left,
        });
    }

    fn again(&mut self, again: &Again) {
        let mut before: Vec<&Earlier> = self
            .earlier
            .iter()
            .filter(|one| one.id == again.id || again.also.contains(&one.id))
            .collect();
        before.sort_by_key(|one| one.number());
        let new = self.new_ones(&again.also);
        let Some((first, others)) = before.split_first() else {
            return;
        };
        let alone = others.is_empty() && new.is_empty();
        let fixed = match (again.status, alone) {
            (Status::Open, _) => Err(None),
            (Status::Fixed, false) => Err(Some("another finding is joined to it".to_owned())),
            (Status::Fixed, true) => self.fixed(again, &first.finding).map_err(Some),
        };
        let mut finding = first.finding.clone();
        if !again.sites.is_empty() {
            finding.sites.retain(|site| !first.changed.contains(site));
        }
        for other in others {
            finding.absorb(&other.finding);
        }
        for one in &new {
            finding.absorb(&one.finding);
        }
        add_all(&mut finding.sites, &again.sites);
        let id = first.id.clone();
        let said = match (&fixed, first.state) {
            (Ok(()), _) => format!("fixed{}", because(&again.why)),
            (Err(Some(why)), _) => format!("open: the checker said it is fixed, but {why}"),
            (Err(None), State::Open) => format!("still open{}", because(&again.why)),
            (Err(None), _) => format!("open again{}", because(&again.why)),
        };
        let left = fixed.is_ok().then(|| Left {
            how: How::Fixed,
            into: String::new(),
            why: again.why.trim().to_owned(),
            quotes: again.quotes.clone(),
        });
        self.did(&id, &first.finding, said, left);
        for other in others {
            let left = Left {
                how: How::Joined,
                into: id.clone(),
                why: String::new(),
                quotes: Vec::new(),
            };
            self.did(
                &other.id,
                &other.finding,
                format!("joined to {id}"),
                Some(left),
            );
        }
        for one in &new {
            self.did(&one.id, &one.finding, format!("joined to {id}"), None);
        }
        let held = Held { id, finding };
        if fixed.is_ok() {
            self.outcome.fixed.push(held);
        } else {
            self.outcome.open.push(held);
        }
    }

    fn fixed(&self, again: &Again, finding: &Finding) -> Result<(), String> {
        let needed = finding.told().len();
        let given: BTreeSet<_> = again
            .quotes
            .iter()
            .map(|quote| (quote.quote.trim(), quote.at.trim(), quote.removed))
            .collect();
        if given.len() < needed {
            return Err(if needed == 1 {
                "it has no quote".to_owned()
            } else {
                format!("it holds {needed} scenarios and not a quote for each")
            });
        }
        again.quotes.iter().try_for_each(|quote| {
            if quote.removed {
                self.texts.finds_removed(&quote.quote, &quote.at)
            } else {
                self.texts.finds(&quote.quote, &quote.at, Takes::Code)
            }
        })
    }

    fn keep(&mut self, keep: &Keep) {
        let from = self.new_ones(&keep.from);
        let Some((first, others)) = from.split_first() else {
            return;
        };
        let mut finding = first.finding.clone();
        for other in others {
            finding.absorb(&other.finding);
        }
        if !others.is_empty() {
            finding.title.clone_from(&keep.finding.title);
            finding.scenario.clone_from(&keep.finding.scenario);
            for (to, text) in [
                (&mut finding.fix, &keep.finding.fix),
                (&mut finding.evidence, &keep.finding.evidence),
            ] {
                if !text.trim().is_empty() {
                    to.clone_from(text);
                }
            }
        }
        add_all(&mut finding.sites, &keep.finding.sites);
        let (had, said) = (finding.severity, keep.finding.severity);
        let mut note = None;
        let mut lowered = None;
        if said > had {
            finding.severity = said;
            note = Some(format!("raised to {}", said.word()));
        } else if said < had {
            let allowed = if lowers(had, said) {
                self.texts.finds(&keep.quote, &keep.at, Takes::CodeOrIssue)
            } else {
                Err("that is not allowed".to_owned())
            };
            note = Some(match allowed {
                Ok(()) => {
                    finding.severity = said;
                    lowered = Some(Left {
                        how: How::Lowered,
                        into: String::new(),
                        why: format!("lowered from {} to {}", had.word(), said.word()),
                        quotes: vec![quoted(&keep.quote, &keep.at)],
                    });
                    format!("lowered to {}, quoting {}", said.word(), keep.at.trim())
                }
                Err(why) => format!(
                    "left at {}: the checker lowered it to {}, but {why}",
                    had.word(),
                    said.word()
                ),
            });
        }
        self.fresh(
            finding,
            from.into_iter().map(|one| (one, note.clone())).collect(),
            lowered,
        );
    }

    fn drop(&mut self, drop: &Drop) {
        let Some(new) = self.new.iter().find(|one| one.id == drop.id) else {
            return;
        };
        let (finding, id) = (&new.finding, &new.id);
        let settled = self.as_settled(drop, finding);
        let found = self.texts.finds(&drop.quote, &drop.at, Takes::CodeOrIssue);
        let dropped = |why: String| {
            Some(Left {
                how: How::Dropped,
                into: String::new(),
                why,
                quotes: if found.is_ok() {
                    vec![quoted(&drop.quote, &drop.at)]
                } else {
                    Vec::new()
                },
            })
        };
        match (settled, found.clone()) {
            (Some(Ok(())), _) => self.did(
                id,
                finding,
                format!("dropped: it is settled as {}", drop.settled.trim()),
                dropped(format!("it is settled as {}", drop.settled.trim())),
            ),
            (_, Ok(())) => self.did(
                id,
                finding,
                format!("dropped{}, quoting {}", because(&drop.why), drop.at.trim()),
                dropped(drop.why.trim().to_owned()),
            ),
            (settled, Err(unquoted)) => {
                let why = settled.and_then(Result::err).unwrap_or(unquoted);
                self.fresh(
                    finding.clone(),
                    vec![(
                        new.clone(),
                        Some(format!("the checker dropped it, but {why}")),
                    )],
                    None,
                );
            }
        }
    }

    fn as_settled(&self, drop: &Drop, finding: &Finding) -> Option<Result<(), String>> {
        let id = drop.settled.trim();
        if id.is_empty() {
            return None;
        }
        let Some(one) = self
            .earlier
            .iter()
            .find(|one| one.id == id && one.settled())
        else {
            return Some(Err(format!("{id} is not settled")));
        };
        let meets = finding
            .sites
            .iter()
            .any(|site| one.finding.sites.iter().any(|other| site.meets(other)));
        Some(if meets {
            Ok(())
        } else {
            Err(format!("it is not at the lines {id} names"))
        })
    }

    fn fresh(&mut self, finding: Finding, from: Vec<(New, Option<String>)>, lowered: Option<Left>) {
        let place = from
            .iter()
            .filter_map(|(one, _)| self.new.iter().position(|new| new.id == one.id))
            .min()
            .unwrap_or(usize::MAX);
        self.fresh.push(Fresh {
            place,
            finding,
            from,
            lowered,
        });
    }

    fn end(mut self) -> Outcome {
        let mut next = self
            .earlier
            .iter()
            .filter_map(Earlier::number)
            .max()
            .unwrap_or(0);
        self.fresh.sort_by_key(|fresh| fresh.place);
        for mut fresh in std::mem::take(&mut self.fresh) {
            next += 1;
            let id = format!("f{next}");
            let joined = fresh.from.len() > 1;
            for (one, note) in &fresh.from {
                let how = if joined { "joined into" } else { "kept as" };
                let note = note
                    .as_ref()
                    .map(|note| format!(", {note}"))
                    .unwrap_or_default();
                let left = fresh.lowered.take().map(|left| Left {
                    into: id.clone(),
                    ..left
                });
                self.did(&one.id, &one.finding, format!("{how} {id}{note}"), left);
            }
            self.outcome.open.push(Held {
                id,
                finding: fresh.finding,
            });
        }
        self.outcome
            .open
            .sort_by_key(|held| super::finding::number(&held.id));
        let order = |id: &str| {
            self.new
                .iter()
                .position(|one| one.id == id)
                .map_or((1, 0), |at| (0, at))
        };
        self.outcome.did.sort_by_key(|did| order(&did.id));
        self.outcome
    }
}

fn quoted(quote: &str, at: &str) -> Quote {
    Quote {
        quote: quote.trim().to_owned(),
        at: at.trim().to_owned(),
        removed: false,
    }
}

fn because(why: &str) -> String {
    let why = why.trim();
    if why.is_empty() {
        String::new()
    } else {
        format!(": {why}")
    }
}
