use std::sync::Arc;

use axum::Json;
use axum::http::StatusCode;
use serde::Serialize;
use serde_json::Value;

use super::{ApiError, blocking, not_finished};
use crate::secrets::{self, Hider, Secrets};

pub(super) async fn answer(
    secrets: Arc<dyn Secrets>,
    given: &impl Serialize,
) -> Result<Json<Value>, ApiError> {
    let value = serde_json::to_value(given).map_err(not_finished)?;
    shown(secrets, value).await.map(Json)
}

pub(super) async fn shown(secrets: Arc<dyn Secrets>, mut value: Value) -> Result<Value, ApiError> {
    blocking(move || hide_known(&mut value, &*secrets).map(|()| value))
        .await?
        .map_err(|Unreadable| not_shown("answer"))
}

pub(super) fn hide_known(value: &mut Value, secrets: &dyn Secrets) -> Result<(), Unreadable> {
    let hider = hider(secrets)?;
    hide_strings(value, &|text| hider.hide(text))
}

pub(super) fn hider(secrets: &dyn Secrets) -> Result<Arc<Hider>, Unreadable> {
    Hider::from_secrets(secrets).map_err(|error| {
        tracing::warn!(%error, "not shown: the secret store could not be read");
        Unreadable
    })
}

pub(super) fn not_shown(what: &str) -> ApiError {
    ApiError::Rejected(
        StatusCode::SERVICE_UNAVAILABLE,
        format!(
            "the secret store could not be read, so the {what}, which must have the known secrets hidden, is not shown"
        ),
    )
}

const JOINT: &str = "\n\u{E000}\n";
const JOINT_MARK: char = '\u{E000}';

#[derive(Debug)]
pub(super) struct Unreadable;

fn strings_of<'a>(value: &'a mut Value, texts: &mut Vec<&'a mut String>) {
    match value {
        Value::String(text) => texts.push(text),
        Value::Array(items) => {
            for item in items {
                strings_of(item, texts);
            }
        }
        Value::Object(fields) => {
            for field in fields.values_mut() {
                strings_of(field, texts);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

pub(super) fn all_unreadable(mut value: Value) -> Value {
    let mut texts = Vec::new();
    strings_of(&mut value, &mut texts);
    for text in texts {
        *text = secrets::HIDDEN_UNREADABLE.to_owned();
    }
    value
}

pub(super) fn hide_strings(
    value: &mut Value,
    hide: &dyn Fn(&str) -> String,
) -> Result<(), Unreadable> {
    let mut texts = Vec::new();
    strings_of(value, &mut texts);
    texts.retain(|text| !text.is_empty());
    if texts.is_empty() {
        return Ok(());
    }
    let read = |text: &str| secrets::if_read(text, hide(text)).ok_or(Unreadable);
    if !texts.iter().any(|text| text.contains(JOINT_MARK)) {
        let joined = texts
            .iter()
            .map(|text| text.as_str())
            .collect::<Vec<_>>()
            .join(JOINT);
        let hidden = read(&joined)?;
        let parts: Vec<&str> = hidden.split(JOINT).collect();
        if parts.len() == texts.len() {
            for (text, part) in texts.into_iter().zip(parts) {
                *text = part.to_owned();
            }
            return Ok(());
        }
    }
    let mut hidden = Vec::with_capacity(texts.len());
    for text in &texts {
        hidden.push(read(text)?);
    }
    for (text, one) in texts.into_iter().zip(hidden) {
        *text = one;
    }
    Ok(())
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::*;

    #[test]
    fn strings_are_hidden_in_one_read_each_on_its_own_and_an_unreadable_store_hides_the_whole() {
        let reads = std::sync::atomic::AtomicUsize::new(0);
        let token = "ghp_0123456789abcdefghij";
        let hide = |text: &str| {
            reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            text.replace(token, "***")
        };
        let mut value = serde_json::json!({
            "a": format!("x {token} y"),
            "b": ["", "plain", {"c": token}],
            "n": 3,
        });
        hide_strings(&mut value, &hide).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"a": "x *** y", "b": ["", "plain", {"c": "***"}], "n": 3})
        );
        assert_eq!(
            reads.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "one read"
        );
        let mut value = serde_json::json!([format!("a{JOINT}b {token}"), "c"]);
        hide_strings(&mut value, &hide).unwrap();
        assert_eq!(value, serde_json::json!([format!("a{JOINT}b ***"), "c"]));
        assert_eq!(JOINT, format!("\n{JOINT_MARK}\n"));
        let mut value = serde_json::json!([format!("a\n{JOINT_MARK}"), format!("b {token}")]);
        hide_strings(&mut value, &hide).unwrap();
        assert_eq!(
            value,
            serde_json::json!([format!("a\n{JOINT_MARK}"), "b ***"])
        );

        let unreadable = |_: &str| crate::secrets::HIDDEN_UNREADABLE.to_owned();
        let mut value = serde_json::json!({"a": "one", "b": "two"});
        assert!(hide_strings(&mut value, &unreadable).is_err());
        let mut value = serde_json::json!({"a": "one"});
        assert!(hide_strings(&mut value, &unreadable).is_err());
        let mut value = serde_json::json!({"a": crate::secrets::HIDDEN_UNREADABLE});
        hide_strings(&mut value, &|text: &str| text.to_owned()).unwrap();
        let mut value = serde_json::json!({"a": "", "n": 1});
        hide_strings(&mut value, &unreadable).unwrap();
    }

    #[test]
    fn strings_hidden_each_on_its_own_are_left_whole_when_one_cannot_be_read() {
        let token = "ghp_0123456789abcdefghij";
        let hide = |text: &str| {
            if text == "b" {
                crate::secrets::HIDDEN_UNREADABLE.to_owned()
            } else {
                text.replace(token, "***")
            }
        };
        let shown = serde_json::json!([format!("a{JOINT_MARK} {token}"), "b"]);
        let mut value = shown.clone();
        assert!(hide_strings(&mut value, &hide).is_err());
        assert_eq!(value, shown);
    }
}
