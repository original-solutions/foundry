use foundry_proto::script::{ScriptBadge, ScriptFact, ScriptTone};
use serde::Serialize;
use serde_json::{Map, Value};

use super::manifest::{WEB_URL, line, line_of, web_url};
use crate::checks::fields::{Fields, owned};
use crate::secrets::Hider;

pub(crate) const BADGE_MAX: usize = 24;
pub(crate) const FACTS_MAX: usize = 8;
pub(crate) const FACT_NAME_MAX: usize = 24;
pub(crate) const FACT_VALUE_MAX: usize = 120;
pub(crate) const MESSAGE_MAX: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub(crate) enum Tone {
    Neutral,
    Good,
    Warn,
    Bad,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub(crate) struct Badge {
    #[cfg_attr(test, schemars(length(min = 1, max = BADGE_MAX), regex(pattern = foundry_proto::script::ONE_LINE)))]
    pub(crate) text: String,
    pub(crate) tone: Tone,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub(crate) struct Fact {
    #[cfg_attr(test, schemars(length(min = 1, max = FACT_NAME_MAX), regex(pattern = foundry_proto::script::ONE_LINE)))]
    pub(crate) name: String,
    #[cfg_attr(test, schemars(length(max = FACT_VALUE_MAX)))]
    pub(crate) value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, schemars(with = "String", regex(pattern = foundry_proto::script::WEB_ADDRESS)))]
    pub(crate) link: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub(crate) struct Answer {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, schemars(with = "Option<Badge>"))]
    pub(crate) badge: Option<Option<Badge>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, schemars(with = "Vec<Fact>", length(max = FACTS_MAX)))]
    pub(crate) facts: Option<Vec<Fact>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, schemars(with = "String", length(max = MESSAGE_MAX)))]
    pub(crate) message: Option<String>,
}

impl From<Tone> for ScriptTone {
    fn from(tone: Tone) -> Self {
        match tone {
            Tone::Neutral => ScriptTone::Neutral,
            Tone::Good => ScriptTone::Good,
            Tone::Warn => ScriptTone::Warn,
            Tone::Bad => ScriptTone::Bad,
        }
    }
}

impl From<Badge> for ScriptBadge {
    fn from(Badge { text, tone }: Badge) -> Self {
        ScriptBadge {
            text,
            tone: tone.into(),
        }
    }
}

impl From<Fact> for ScriptFact {
    fn from(Fact { name, value, link }: Fact) -> Self {
        ScriptFact { name, value, link }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unread {
    NotAnObject,
    Broken(Vec<String>),
}

impl Answer {
    pub(crate) fn read(output: &[u8]) -> Result<Self, Unread> {
        if output.trim_ascii().is_empty() {
            return Ok(Self::default());
        }
        let map: Map<String, Value> =
            serde_json::from_slice(output).map_err(|_| Unread::NotAnObject)?;
        let fields = Fields::of(map);
        let mut broken = Vec::new();
        let answer = Self {
            badge: badge(&fields, &mut broken),
            facts: facts(&fields, &mut broken),
            message: kept(
                &mut broken,
                fields.given("message", &text_of(MESSAGE_MAX), |value| {
                    text(value, MESSAGE_MAX)
                }),
            )
            .flatten(),
        };
        if broken.is_empty() {
            Ok(answer)
        } else {
            Err(Unread::Broken(broken))
        }
    }

    pub(crate) fn hidden(mut self, hider: &Hider) -> Self {
        let badge = self.badge.iter_mut().flatten().map(|badge| &mut badge.text);
        let facts = self.facts.iter_mut().flatten().flat_map(|fact| {
            [&mut fact.name, &mut fact.value]
                .into_iter()
                .chain(&mut fact.link)
        });
        for text in badge.chain(facts).chain(&mut self.message) {
            *text = hider.hide(text);
        }
        self
    }
}

fn text(value: &Value, most: usize) -> Option<String> {
    owned(value, |text| text.chars().count() <= most)
}

fn text_of(most: usize) -> String {
    format!("text of at most {most} characters")
}

fn kept<T>(broken: &mut Vec<String>, read: Result<T, String>) -> Option<T> {
    read.map_err(|reason| broken.push(reason)).ok()
}

fn badge(fields: &Fields, broken: &mut Vec<String>) -> Option<Option<Badge>> {
    let value = fields.get("badge")?;
    if value.is_null() {
        return Some(None);
    }
    let rule = "an object with a text and a tone, or null";
    let badge = kept(broken, fields.under("badge", value, rule))?;
    let text = kept(
        broken,
        badge.needed("text", &line_of(BADGE_MAX), |value| line(value, BADGE_MAX)),
    );
    let tone = kept(
        broken,
        badge.needed("tone", "neutral, good, warn or bad", tone),
    );
    Some(Some(Badge {
        text: text?,
        tone: tone?,
    }))
}

fn tone(value: &Value) -> Option<Tone> {
    match value.as_str()? {
        "neutral" => Some(Tone::Neutral),
        "good" => Some(Tone::Good),
        "warn" => Some(Tone::Warn),
        "bad" => Some(Tone::Bad),
        _ => None,
    }
}

fn facts(fields: &Fields, broken: &mut Vec<String>) -> Option<Vec<Fact>> {
    let items = kept(
        broken,
        fields.given(
            "facts",
            &format!("a list of at most {FACTS_MAX} facts"),
            |value| {
                value
                    .as_array()
                    .filter(|items| items.len() <= FACTS_MAX)
                    .cloned()
            },
        ),
    )??;
    let mut facts = Vec::new();
    for (at, item) in items.iter().enumerate() {
        facts.extend(fact(fields, at, item, broken));
    }
    Some(facts)
}

fn fact(fields: &Fields, at: usize, item: &Value, broken: &mut Vec<String>) -> Option<Fact> {
    let rule = "an object with a name and a value";
    let fact = kept(broken, fields.under(&format!("facts[{at}]"), item, rule))?;
    let name = kept(
        broken,
        fact.needed("name", &line_of(FACT_NAME_MAX), |value| {
            line(value, FACT_NAME_MAX)
        }),
    );
    let value = kept(
        broken,
        fact.needed("value", &text_of(FACT_VALUE_MAX), |value| {
            text(value, FACT_VALUE_MAX)
        }),
    );
    let link = kept(broken, fact.given("link", WEB_URL, web_url));
    Some(Fact {
        name: name?,
        value: value?,
        link: link?,
    })
}

#[cfg(test)]
mod tests;
