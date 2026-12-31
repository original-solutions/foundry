use serde::Serialize;

use crate::secrets::Hider;

pub(crate) const BADGE_MAX: usize = 24;
pub(crate) const FACTS_MAX: usize = 8;
pub(crate) const FACT_NAME_MAX: usize = 24;
pub(crate) const FACT_VALUE_MAX: usize = 120;
pub(crate) const MESSAGE_MAX: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Tone {
    Neutral,
    Good,
    Warn,
    Bad,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Badge {
    pub(crate) text: String,
    pub(crate) tone: Tone,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Fact {
    pub(crate) name: String,
    pub(crate) value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) link: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Answer {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) badge: Option<Option<Badge>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) facts: Option<Vec<Fact>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) message: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unread {
    NotAnObject,
    Broken(Vec<String>),
}

impl Answer {
    pub(crate) fn read(output: &[u8]) -> Result<Self, Unread> {
        let _ = output;
        todo!()
    }

    pub(crate) fn hidden(self, _: &Hider) -> Self {
        self
    }
}

#[cfg(test)]
mod tests;
