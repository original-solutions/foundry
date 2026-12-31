use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{CONTRACT, Reason};

const FINDINGS_AT_MOST: usize = 50;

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

#[derive(Deserialize)]
struct Answer {
    result: Word,
    #[serde(default)]
    findings: Vec<Finding>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Word {
    Pass,
    Findings,
}

pub(super) fn read(stdout: &[u8], head: &str) -> Result<Vec<Finding>, Reason> {
    let value: Value = serde_json::from_slice(stdout).map_err(|_| Reason::AnswerInvalid)?;
    let contract = value.get("contract").and_then(Value::as_u64);
    if contract.ok_or(Reason::AnswerInvalid)? != u64::from(CONTRACT) {
        return Err(Reason::WrongContract);
    }
    let answered = value.get("head").and_then(Value::as_str);
    if answered.ok_or(Reason::AnswerInvalid)? != head {
        return Err(Reason::WrongHead);
    }
    let answer: Answer = serde_json::from_value(value).map_err(|_| Reason::AnswerInvalid)?;
    let count = answer.findings.len();
    match answer.result {
        Word::Pass if count > 0 => Err(Reason::PassWithFindings),
        Word::Findings if count == 0 => Err(Reason::FindingsEmpty),
        Word::Findings if count > FINDINGS_AT_MOST => Err(Reason::TooManyFindings),
        _ if answer.findings.iter().any(is_unnamed) => Err(Reason::AnswerInvalid),
        _ => Ok(answer.findings),
    }
}

fn is_unnamed(finding: &Finding) -> bool {
    finding.id.trim().is_empty() || finding.title.trim().is_empty()
}
