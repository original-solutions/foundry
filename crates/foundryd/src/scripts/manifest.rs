use foundry_proto::script::{
    ABOUT_MAX, ACTIONS_MAX, HELP_MAX, LABEL_MAX, MANIFEST_BYTES_MAX, NUMBER_MAX, NUMBER_MIN,
    OPTION_MAX, OPTIONS_MAX, OPTIONS_MIN, SCRIPT_CONTRACT, SCRIPT_KIND, SETTINGS_MAX, ScriptAction,
    ScriptControl, ScriptLink, ScriptManifest, ScriptSetting, TEXT_MAX,
};
use serde_json::Value;

use crate::checks::fields::{Fields, named_once, owned, strings};
use crate::checks::package::FILE;
use crate::public_event::PublicEvent;
use crate::secrets::is_web_url;

const LINE: &str = "one line that is not empty";

pub fn parse(bytes: &[u8]) -> Result<ScriptManifest, String> {
    if bytes.len() > MANIFEST_BYTES_MAX {
        return Err(format!(
            "{FILE}: must be at most {} KB",
            MANIFEST_BYTES_MAX / 1024
        ));
    }
    let fields = Fields::of_file(FILE, bytes)?;
    Ok(ScriptManifest {
        kind: fields.needed("kind", "\"script\"", |value| {
            owned(value, |kind| kind == SCRIPT_KIND)
        })?,
        contract: fields.contract(SCRIPT_CONTRACT)?,
        name: fields.name()?,
        version: fields.version()?,
        about: fields.given("about", &line_of(ABOUT_MAX), |value| line(value, ABOUT_MAX))?,
        run: fields.run()?,
        minutes: fields.minutes()?.unwrap_or(1),
        events: fields
            .given("events", &events_rule(), events)?
            .unwrap_or_default(),
        actions: actions(&fields)?,
        link: link(&fields)?,
        settings: settings(&fields)?,
        secrets: fields.secrets()?.unwrap_or_default(),
    })
}

pub(crate) fn line(value: &Value, most: usize) -> Option<String> {
    owned(value, |text| {
        (1..=most).contains(&text.chars().count()) && !text.contains(char::is_control)
    })
}

pub(crate) fn line_of(most: usize) -> String {
    format!("one line of 1 to {most} characters")
}

fn any_line(value: &Value) -> Option<String> {
    line(value, usize::MAX)
}

fn events_rule() -> String {
    let names: Vec<&str> = PublicEvent::ALL.iter().map(|event| event.name()).collect();
    format!(
        "a list of events, each named once, from {}",
        names.join(", ")
    )
}

fn events(value: &Value) -> Option<Vec<String>> {
    strings(value).filter(|names| {
        named_once(names)
            && names
                .iter()
                .all(|name| PublicEvent::ALL.iter().any(|event| event.name() == name))
    })
}

fn listed<T>(
    fields: &Fields,
    name: &str,
    most: usize,
    read: impl Fn(&Fields) -> Result<T, String>,
) -> Result<Vec<T>, String> {
    let rule = format!("a list of at most {most}");
    let items = fields
        .given(name, &rule, |value| {
            value
                .as_array()
                .filter(|items| items.len() <= most)
                .cloned()
        })?
        .unwrap_or_default();
    items
        .iter()
        .enumerate()
        .map(|(at, item)| read(&fields.under(&format!("{name}[{at}]"), item, "a JSON object")?))
        .collect()
}

fn each_id_once<'a>(
    fields: &Fields,
    name: &str,
    ids: impl Iterator<Item = &'a str>,
) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    for (at, id) in ids.enumerate() {
        if !seen.insert(id) {
            return Err(fields.wrong(&format!("{name}[{at}].id"), "an id no other one has"));
        }
    }
    Ok(())
}

fn actions(fields: &Fields) -> Result<Vec<ScriptAction>, String> {
    let actions = listed(fields, "actions", ACTIONS_MAX, |action| {
        Ok(ScriptAction {
            id: action.needed("id", "letters, digits, _ and -", |value| {
                owned(value, |id| is_id(id, "_-"))
            })?,
            label: action.needed("label", LINE, any_line)?,
            confirm: action.given("confirm", LINE, any_line)?,
        })
    })?;
    each_id_once(fields, "actions", actions.iter().map(|action| &*action.id))?;
    Ok(actions)
}

fn is_id(id: &str, marks: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|letter| letter.is_ascii_alphanumeric() || marks.contains(letter))
}

pub(crate) fn web_url(value: &Value) -> Option<String> {
    owned(value, |url| {
        is_web_url(url) && !url.contains(char::is_control)
    })
}

pub(crate) const WEB_URL: &str = "an http or https address";

fn link(fields: &Fields) -> Result<Option<ScriptLink>, String> {
    let Some(value) = fields.get("link") else {
        return Ok(None);
    };
    let link = fields.under("link", value, "an object with a label and a url")?;
    Ok(Some(ScriptLink {
        label: link.needed("label", LINE, any_line)?,
        url: link.needed("url", WEB_URL, web_url)?,
    }))
}

fn settings(fields: &Fields) -> Result<Vec<ScriptSetting>, String> {
    let settings = listed(fields, "settings", SETTINGS_MAX, setting)?;
    each_id_once(
        fields,
        "settings",
        settings.iter().map(|setting| &*setting.id),
    )?;
    Ok(settings)
}

fn setting(fields: &Fields) -> Result<ScriptSetting, String> {
    Ok(ScriptSetting {
        id: fields.needed("id", "letters, digits and _", |value| {
            owned(value, |id| is_id(id, "_"))
        })?,
        label: fields.needed("label", &line_of(LABEL_MAX), |value| line(value, LABEL_MAX))?,
        help: fields.given("help", &line_of(HELP_MAX), |value| line(value, HELP_MAX))?,
        section: fields.given("section", LINE, any_line)?,
        per_project: fields
            .given("per_project", "true or false", Value::as_bool)?
            .unwrap_or_default(),
        control: control(fields)?,
    })
}

fn control(fields: &Fields) -> Result<ScriptControl, String> {
    let kind = fields.needed("type", "switch, choice, number or text", |value| {
        owned(value, |kind| {
            ["switch", "choice", "number", "text"].contains(&kind)
        })
    })?;
    let mut control = match &*kind {
        "switch" => ScriptControl::Switch { default: false },
        "choice" => ScriptControl::Choice {
            options: fields.needed("options", &options_rule(), options)?,
            default: String::new(),
        },
        "number" => {
            let min = fields.needed("min", &whole_from(NUMBER_MIN, NUMBER_MAX), |value| {
                whole(value, NUMBER_MIN, NUMBER_MAX)
            })?;
            let max = fields.needed("max", &whole_from(min, NUMBER_MAX), |value| {
                whole(value, min, NUMBER_MAX)
            })?;
            ScriptControl::Number {
                min,
                max,
                unit: fields.given("unit", LINE, any_line)?,
                default: min,
            }
        }
        _ => ScriptControl::Text {
            default: String::new(),
        },
    };
    let rule = value_rule(&control);
    let default = fields.needed("default", &rule, |value| {
        takes(&control, value).then(|| value.clone())
    })?;
    match &mut control {
        ScriptControl::Switch { default: held } => *held = default.as_bool().unwrap_or_default(),
        ScriptControl::Choice { default: held, .. } | ScriptControl::Text { default: held } => {
            *held = default.as_str().unwrap_or_default().to_owned();
        }
        ScriptControl::Number { default: held, .. } => *held = default.as_i64().unwrap_or_default(),
        ScriptControl::Unknown => {}
    }
    Ok(control)
}

fn options_rule() -> String {
    format!(
        "a list of {OPTIONS_MIN} to {OPTIONS_MAX} options, each one line of 1 to {OPTION_MAX} \
         characters and named once"
    )
}

fn options(value: &Value) -> Option<Vec<String>> {
    let options: Vec<String> = value
        .as_array()?
        .iter()
        .map(|option| line(option, OPTION_MAX))
        .collect::<Option<_>>()?;
    ((OPTIONS_MIN..=OPTIONS_MAX).contains(&options.len()) && named_once(&options))
        .then_some(options)
}

fn whole_from(min: i64, max: i64) -> String {
    format!("a whole number from {min} to {max}")
}

fn whole(value: &Value, min: i64, max: i64) -> Option<i64> {
    value.as_i64().filter(|number| (min..=max).contains(number))
}

pub(crate) fn value_rule(control: &ScriptControl) -> String {
    match control {
        ScriptControl::Switch { .. } => "true or false".into(),
        ScriptControl::Choice { options, .. } => format!("one of {}", options.join(", ")),
        ScriptControl::Number { min, max, .. } => whole_from(*min, *max),
        ScriptControl::Text { .. } => format!("one line of at most {TEXT_MAX} characters"),
        ScriptControl::Unknown => "a setting this version of Foundry knows".into(),
    }
}

pub(crate) fn takes(control: &ScriptControl, value: &Value) -> bool {
    match control {
        ScriptControl::Switch { .. } => value.is_boolean(),
        ScriptControl::Choice { options, .. } => value
            .as_str()
            .is_some_and(|text| options.iter().any(|option| option == text)),
        ScriptControl::Number { min, max, .. } => whole(value, *min, *max).is_some(),
        ScriptControl::Text { .. } => value.as_str().is_some_and(|text| {
            text.chars().count() <= TEXT_MAX && !text.contains(char::is_control)
        }),
        ScriptControl::Unknown => false,
    }
}

#[cfg(test)]
pub(crate) mod tests;
