use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use foundry_proto::settings::{
    Edit, PersonaChange, PromptChange, PromptText, ReviewGateChange, SettingKey, SharedSettings,
};
use serde::Serialize;
use serde_json::{Map, Value};

use super::factory::{COPY_WAIT, copy_since};
use super::{ApiError, Body, on_store, unprocessable, unprocessable_field};
use crate::coordinator::Coordinator;
use crate::review_personas::{self, PERSONAS, Persona};
use crate::store::Store;

const NOT_A_SWITCH: &str = "This is on or off.";
const NOT_A_TEXT: &str = "A prompt is text, or null for its default.";

struct Held {
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
}

pub fn router(coordinator: Arc<Coordinator>, store: Arc<Mutex<Store>>) -> Router {
    Router::new()
        .route("/api/review-gate/settings", get(read).post(save))
        .with_state(Arc::new(Held { coordinator, store }))
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct ReviewGateView {
    built_in: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    built_in_refused: Option<String>,
    personas: Vec<PersonaView>,
    shared: PromptView,
    checker: PromptView,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct PersonaView {
    id: &'static str,
    name: &'static str,
    on: bool,
    default_prompt: &'static str,
    prompt: String,
    edited: bool,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct PromptView {
    default_prompt: &'static str,
    prompt: String,
    edited: bool,
}

impl PromptView {
    fn of(default_prompt: &'static str, held: Option<&PromptText>) -> Self {
        Self {
            default_prompt,
            prompt: held.map_or_else(|| default_prompt.to_owned(), |text| text.0.clone()),
            edited: held.is_some(),
        }
    }
}

impl ReviewGateView {
    fn of(settings: &SharedSettings, coordinator: &Coordinator) -> Self {
        let held = &settings.review_gate;
        let personas = PERSONAS
            .iter()
            .map(|persona| {
                let kept = held.personas.get(persona.id);
                let PromptView {
                    default_prompt,
                    prompt,
                    edited,
                } = PromptView::of(persona.prompt(), kept.and_then(|edit| edit.prompt.as_ref()));
                PersonaView {
                    id: persona.id,
                    name: persona.name(),
                    on: persona.is_on(held),
                    default_prompt,
                    prompt,
                    edited,
                }
            })
            .collect();
        Self {
            built_in: held.built_in,
            built_in_refused: coordinator.built_in_review_refused(settings),
            personas,
            shared: PromptView::of(review_personas::shared_rules(), held.shared.as_ref()),
            checker: PromptView::of(review_personas::checker(), held.checker.as_ref()),
        }
    }
}

async fn read(State(held): State<Arc<Held>>) -> Result<Json<ReviewGateView>, ApiError> {
    let settings = on_store(&held.store, |store| store.settings()).await?;
    Ok(Json(ReviewGateView::of(&settings, &held.coordinator)))
}

async fn save(
    State(held): State<Arc<Held>>,
    Body(sent): Body<Value>,
) -> Result<Json<ReviewGateView>, ApiError> {
    let change = change_of(sent)?;
    let stored = on_store(&held.store, |store| store.settings()).await?;
    if let Some(refused) = review_personas::refused(&stored.review_gate, &change) {
        return Err(unprocessable_field(refused.why.to_owned(), &refused.field));
    }
    let settings = review_personas::folded(&stored.review_gate, &change);
    let edit = Edit::SetReviewGate {
        change,
        settings: settings.clone(),
    };
    let stamp = held.coordinator.edit(edit).await?;
    let saved = match copy_since(&held.store, &[SettingKey::ReviewGate], stamp, COPY_WAIT).await {
        Some(saved) => saved,
        None => SharedSettings {
            review_gate: settings,
            ..stored
        },
    };
    Ok(Json(ReviewGateView::of(&saved, &held.coordinator)))
}

fn change_of(sent: Value) -> Result<ReviewGateChange, ApiError> {
    let mut sent = object(sent, "the review gate settings")?;
    let change = ReviewGateChange {
        built_in: switch(sent.remove("built_in"), "built_in")?,
        personas: match sent.remove("personas") {
            Some(personas) => personas_of(personas)?,
            None => BTreeMap::new(),
        },
        shared: prompt(sent.remove("shared"), "shared")?,
        checker: prompt(sent.remove("checker"), "checker")?,
    };
    nothing_left(&sent, "the review gate settings")?;
    Ok(change)
}

fn personas_of(sent: Value) -> Result<BTreeMap<String, PersonaChange>, ApiError> {
    object(sent, "the personas")?
        .into_iter()
        .map(|(id, sent)| {
            if Persona::of(&id).is_none() {
                return Err(unprocessable(
                    "the review gate settings name a persona this build does not have".to_owned(),
                ));
            }
            let mut sent = object(sent, "a persona")?;
            let change = PersonaChange {
                on: switch(sent.remove("on"), &format!("personas.{id}.on"))?,
                prompt: prompt(sent.remove("prompt"), &format!("personas.{id}.prompt"))?,
            };
            nothing_left(&sent, "a persona")?;
            Ok((id, change))
        })
        .collect()
}

fn object(sent: Value, what: &str) -> Result<Map<String, Value>, ApiError> {
    match sent {
        Value::Object(sent) => Ok(sent),
        _ => Err(unprocessable(format!("{what} are sent as an object"))),
    }
}

fn nothing_left(sent: &Map<String, Value>, what: &str) -> Result<(), ApiError> {
    if sent.is_empty() {
        return Ok(());
    }
    Err(unprocessable(format!(
        "{what} hold a field this build does not know"
    )))
}

fn switch(sent: Option<Value>, field: &str) -> Result<Option<bool>, ApiError> {
    match sent {
        None => Ok(None),
        Some(Value::Bool(on)) => Ok(Some(on)),
        Some(_) => Err(unprocessable_field(NOT_A_SWITCH.to_owned(), field)),
    }
}

fn prompt(sent: Option<Value>, field: &str) -> Result<Option<PromptChange>, ApiError> {
    match sent {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(PromptChange::Default)),
        Some(Value::String(text)) => Ok(Some(PromptChange::Text(PromptText(text)))),
        Some(_) => Err(unprocessable_field(NOT_A_TEXT.to_owned(), field)),
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
