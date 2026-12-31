use serde::{Deserialize, Serialize};

use super::Reason;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Finding {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

pub(super) fn read(_stdout: &[u8], _head: &str) -> Result<Vec<Finding>, Reason> {
    Ok(Vec::new())
}
