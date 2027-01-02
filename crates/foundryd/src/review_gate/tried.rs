use std::path::PathBuf;

use foundry_proto::ids::ProjectId;
use serde::{Deserialize, Serialize};

use super::finding::Earlier;
use super::run::Reviewed;

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct TryAsked {
    pub(crate) project: ProjectId,
    pub(crate) base: String,
    pub(crate) head: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) since: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pull_request: Option<u64>,
    pub(crate) checkout: PathBuf,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) issue: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) comments: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) earlier: Vec<Earlier>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) personas: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum TryState {
    Running,
    Done { result: Box<Reviewed> },
    Incomplete { why: String },
}
