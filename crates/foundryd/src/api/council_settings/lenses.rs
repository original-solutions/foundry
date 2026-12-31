use foundry_proto::ids::LensId;
use foundry_proto::settings::{AddedLens, CouncilLens, CouncilSettings};
use serde_json::{Map, Value};

use crate::api::{ApiError, unprocessable, unprocessable_field};

const NAME_CHARS: usize = 60;
const QUESTION_CHARS: usize = 2000;
const BUILT_IN_NAMES: [&str; 3] = ["Correctness", "Shipping risk", "Intent"];

pub(super) fn held<'a>(stored: &'a CouncilSettings, id: &Value) -> Option<&'a AddedLens> {
    let id: LensId = serde_json::from_value(id.clone()).ok()?;
    stored.lenses.iter().find(|lens| lens.id == id)
}

pub(super) fn read(sent: &Value, stored: &CouncilSettings) -> Result<Vec<AddedLens>, ApiError> {
    let entries = match sent {
        Value::Null => return Ok(Vec::new()),
        Value::Array(entries) => entries,
        _ => {
            return Err(unprocessable_field(
                "lenses is a list of added lenses".to_owned(),
                "lenses",
            ));
        }
    };
    let mut lenses: Vec<AddedLens> = Vec::with_capacity(entries.len());
    for (at, entry) in entries.iter().enumerate() {
        let name = format!("lenses_{at}");
        let Value::Object(entry) = entry else {
            return Err(unprocessable(format!(
                "an added lens is an object of id, name and question; {name} sends {entry}"
            )));
        };
        lenses.push(read_one(&name, entry, stored, &lenses)?);
    }
    Ok(lenses)
}

fn read_one(
    at: &str,
    entry: &Map<String, Value>,
    stored: &CouncilSettings,
    before: &[AddedLens],
) -> Result<AddedLens, ApiError> {
    if let Some(key) = entry
        .keys()
        .find(|key| !matches!(key.as_str(), "id" | "name" | "question"))
    {
        return Err(unprocessable(format!(
            "an added lens takes id, name and question only; {at} sends \"{key}\""
        )));
    }
    let refused =
        |why: String, field: &str| Err(unprocessable_field(why, &format!("{at}_{field}")));
    let held = match entry.get("id") {
        None | Some(Value::Null) => None,
        Some(id) => {
            let built_in = CouncilLens::ALL
                .iter()
                .any(|lens| id.as_str() == Some(lens.as_str()));
            if built_in {
                return refused(
                    "Correctness, Shipping risk and Intent cannot be changed.".to_owned(),
                    "id",
                );
            }
            let Some(held) = held(stored, id) else {
                return refused("The council has no lens with this id.".to_owned(), "id");
            };
            if before.iter().any(|lens| lens.id == held.id) {
                return refused("This lens is in the list twice.".to_owned(), "id");
            }
            Some(held)
        }
    };
    let text = |key: &str| {
        let text = entry.get(key).and_then(Value::as_str).unwrap_or_default();
        text.trim().to_owned()
    };
    let name = text("name");
    let question = text("question");
    match held {
        Some(held) if held.name.trim() != name => {
            return refused(
                "A lens keeps its name. Remove it and add another.".to_owned(),
                "name",
            );
        }
        None if !fits(&name, NAME_CHARS) || name.chars().any(char::is_control) => {
            return refused(
                format!("A lens needs a name of up to {NAME_CHARS} characters."),
                "name",
            );
        }
        _ => {}
    }
    let folded = name.to_lowercase();
    let taken = BUILT_IN_NAMES
        .into_iter()
        .chain(before.iter().map(|lens| lens.name.trim()))
        .any(|other| other.to_lowercase() == folded);
    if taken {
        return refused("A lens with this name exists.".to_owned(), "name");
    }
    if held.is_none_or(|held| held.question.trim() != question) && !fits(&question, QUESTION_CHARS)
    {
        return refused(
            format!("A lens needs a question of up to {QUESTION_CHARS} characters."),
            "question",
        );
    }
    Ok(AddedLens {
        id: held.map_or_else(LensId::random, |held| held.id),
        name: held.map_or(name, |held| held.name.clone()),
        question,
    })
}

fn fits(text: &str, most: usize) -> bool {
    !text.is_empty() && text.chars().count() <= most
}

pub(super) fn refuse_removing_a_used_one(
    settings: &CouncilSettings,
    stored: &CouncilSettings,
) -> Result<(), ApiError> {
    let removed = stored
        .lenses
        .iter()
        .filter(|lens| settings.lenses.iter().all(|kept| kept.id != lens.id));
    for lens in removed {
        let used = CouncilLens::Added(lens.id);
        if settings.seats().iter().any(|seat| seat.lens == used) {
            return Err(unprocessable_field(
                format!("A seat uses the lens {}. Change the seat first.", lens.name),
                "lenses",
            ));
        }
    }
    Ok(())
}
