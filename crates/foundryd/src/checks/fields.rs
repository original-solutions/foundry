use serde_json::{Map, Value};

use crate::secrets::{is_plugin_name, is_plugin_secret_name};

const VERSION_MAX: usize = foundry_proto::script::VERSION_MAX;
pub(super) const MINUTES_MAX: u32 = foundry_proto::script::MINUTES_MAX;

pub(crate) struct Fields {
    at: String,
    map: Map<String, Value>,
}

pub(crate) const NAME_RULE: &str = "lowercase letters, digits and -, starting with a letter or a digit, at most 40 characters, \
     and not review-gate or council";

impl Fields {
    pub(crate) fn of_file(file: &str, bytes: &[u8]) -> Result<Self, String> {
        let map = serde_json::from_slice(bytes)
            .map_err(|error| format!("{file}: must be one JSON object: {error}"))?;
        Ok(Self {
            at: format!("{file}: "),
            map,
        })
    }

    pub(crate) fn of(map: Map<String, Value>) -> Self {
        Self {
            at: String::new(),
            map,
        }
    }

    pub(crate) fn under(&self, name: &str, value: &Value, rule: &str) -> Result<Self, String> {
        let map = value.as_object().ok_or_else(|| self.wrong(name, rule))?;
        Ok(Self {
            at: format!("{}{name}.", self.at),
            map: map.clone(),
        })
    }

    pub(crate) fn wrong(&self, name: &str, rule: &str) -> String {
        format!("{}{name}: must be {rule}", self.at)
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Value> {
        self.map.get(name)
    }

    pub(crate) fn needed<T>(
        &self,
        name: &str,
        rule: &str,
        read: impl FnOnce(&Value) -> Option<T>,
    ) -> Result<T, String> {
        let value = self
            .get(name)
            .ok_or_else(|| format!("{}{name}: is missing; it must be {rule}", self.at))?;
        read(value).ok_or_else(|| self.wrong(name, rule))
    }

    pub(crate) fn given<T>(
        &self,
        name: &str,
        rule: &str,
        read: impl FnOnce(&Value) -> Option<T>,
    ) -> Result<Option<T>, String> {
        self.get(name)
            .map(|value| read(value).ok_or_else(|| self.wrong(name, rule)))
            .transpose()
    }

    pub(crate) fn name(&self) -> Result<String, String> {
        self.needed("name", NAME_RULE, |value| owned(value, is_plugin_name))
    }

    pub(crate) fn version(&self) -> Result<String, String> {
        self.needed(
            "version",
            "1 to 64 visible ASCII characters with no space",
            |value| {
                owned(value, |version| {
                    (1..=VERSION_MAX).contains(&version.len())
                        && version.bytes().all(|byte| byte.is_ascii_graphic())
                })
            },
        )
    }

    pub(crate) fn contract(&self, contract: u32) -> Result<u32, String> {
        self.needed(
            "contract",
            &format!("{contract}, the only contract this foundryd runs"),
            |value| (value.as_u64() == Some(u64::from(contract))).then_some(contract),
        )
    }

    pub(crate) fn run(&self) -> Result<Vec<String>, String> {
        self.needed(
            "run",
            "a list of the command and its arguments, with a command that is not empty",
            |value| {
                strings(value).filter(|run| {
                    run.first().is_some_and(|command| !command.is_empty())
                        && run.iter().all(|argument| !argument.contains('\0'))
                })
            },
        )
    }

    pub(crate) fn minutes(&self) -> Result<Option<u32>, String> {
        self.given("minutes", MINUTES_RULE, minutes)
    }

    pub(crate) fn minutes_needed(&self) -> Result<u32, String> {
        self.needed("minutes", MINUTES_RULE, minutes)
    }

    pub(crate) fn secrets(&self) -> Result<Option<Vec<String>>, String> {
        self.given("secrets", SECRETS_RULE, secrets)
    }

    pub(crate) fn secrets_needed(&self) -> Result<Vec<String>, String> {
        self.needed("secrets", SECRETS_RULE, secrets)
    }
}

const MINUTES_RULE: &str = "a whole number from 1 to 30";
const SECRETS_RULE: &str = "a list of names, each letters, digits and _, not starting with a \
                            digit, at most 64 characters, and named once";

fn minutes(value: &Value) -> Option<u32> {
    value
        .as_u64()
        .and_then(|minutes| u32::try_from(minutes).ok())
        .filter(|minutes| (1..=MINUTES_MAX).contains(minutes))
}

fn secrets(value: &Value) -> Option<Vec<String>> {
    strings(value)
        .filter(|names| named_once(names) && names.iter().all(|name| is_plugin_secret_name(name)))
}

pub(crate) fn owned(value: &Value, good: impl FnOnce(&str) -> bool) -> Option<String> {
    value.as_str().filter(|text| good(text)).map(str::to_owned)
}

pub(crate) fn named_once(names: &[String]) -> bool {
    names
        .iter()
        .enumerate()
        .all(|(at, name)| !names[..at].contains(name))
}

pub(crate) fn strings(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|item| item.as_str().map(str::to_owned))
        .collect()
}
