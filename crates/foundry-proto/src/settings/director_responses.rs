use serde::{Deserialize, Deserializer, Serialize};

use super::{DirectorSettings, DisputedFindingMode, NeedsInfoMode, SharedSettings, StuckRetryMode};
use crate::ids::ProjectId;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ProjectNeedsInfo {
    Draft,
    #[default]
    #[serde(other)]
    Off,
}

impl ProjectNeedsInfo {
    pub fn as_str(self) -> &'static str {
        NeedsInfoMode::from(self).as_str()
    }
}

impl From<ProjectNeedsInfo> for NeedsInfoMode {
    fn from(word: ProjectNeedsInfo) -> Self {
        match word {
            ProjectNeedsInfo::Draft => Self::Draft,
            ProjectNeedsInfo::Off => Self::Off,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(default)]
pub struct DirectorResponses {
    #[serde(
        deserialize_with = "word_or_off",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub needs_info: Option<ProjectNeedsInfo>,
    #[serde(
        deserialize_with = "word_or_off",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub stuck_retry: Option<StuckRetryMode>,
    #[serde(
        deserialize_with = "word_or_off",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub disputed_finding: Option<DisputedFindingMode>,
}

impl DirectorResponses {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

fn word_or_off<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let word = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(word.map(|word| serde_json::from_value(word).unwrap_or_default()))
}

impl SharedSettings {
    pub fn director_of(&self, project: ProjectId) -> DirectorSettings {
        let own = self
            .project_factory
            .get(&project)
            .map(|factory| factory.director_responses)
            .unwrap_or_default();
        let mut director = self.director.clone();
        if let Some(word) = own.needs_info {
            director.needs_info = word.into();
        }
        if let Some(word) = own.stuck_retry {
            director.stuck_retry = word;
        }
        if let Some(word) = own.disputed_finding {
            director.disputed_finding = word;
        }
        director
    }
}
