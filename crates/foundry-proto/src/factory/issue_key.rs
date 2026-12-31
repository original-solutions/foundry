use std::fmt;
use std::str::FromStr;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::canonical;

const PREFIX_MAX: usize = 10;

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(
    any(test, feature = "ts"),
    derive(ts_rs::TS),
    ts(type = "number | string")
)]
pub struct IssueKey {
    prefix: [u8; PREFIX_MAX],
    number: u64,
}

impl IssueKey {
    pub fn new(prefix: &str, number: u64) -> Result<Self, String> {
        let mut bytes = prefix.bytes();
        let well_formed = bytes.next().is_some_and(|b| b.is_ascii_uppercase())
            && bytes.all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        if !well_formed || prefix.len() > PREFIX_MAX {
            return Err(format!(
                "{prefix:?} is not an issue key's prefix: expected a capital letter, then up to {} capital letters and digits",
                PREFIX_MAX - 1
            ));
        }
        let mut padded = [0; PREFIX_MAX];
        padded[..prefix.len()].copy_from_slice(prefix.as_bytes());
        Ok(Self {
            prefix: padded,
            number,
        })
    }

    pub fn prefix(&self) -> Option<&str> {
        let len = self
            .prefix
            .iter()
            .position(|b| *b == 0)
            .unwrap_or(PREFIX_MAX);
        std::str::from_utf8(&self.prefix[..len])
            .ok()
            .filter(|prefix| !prefix.is_empty())
    }

    pub fn number(self) -> u64 {
        self.number
    }

    pub fn plain(self) -> Option<u64> {
        self.prefix().is_none().then_some(self.number)
    }

    pub fn shown(self) -> String {
        format!("{self:#}")
    }

    pub fn in_repo(self, repo: &str) -> String {
        match self.plain() {
            Some(number) => format!("{repo}#{number}"),
            None => format!("{repo} {self}"),
        }
    }
}

impl From<u64> for IssueKey {
    fn from(number: u64) -> Self {
        Self {
            prefix: [0; PREFIX_MAX],
            number,
        }
    }
}

impl PartialEq<u64> for IssueKey {
    fn eq(&self, number: &u64) -> bool {
        self.plain() == Some(*number)
    }
}

impl fmt::Display for IssueKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.prefix() {
            Some(prefix) => write!(f, "{prefix}-{}", self.number),
            None if f.alternate() => write!(f, "#{}", self.number),
            None => write!(f, "{}", self.number),
        }
    }
}

impl fmt::Debug for IssueKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

impl FromStr for IssueKey {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let refused = || {
            format!(
                "{text:?} is not an issue key: expected a number, or a prefix, `-` and a number"
            )
        };
        match text.split_once('-') {
            None => canonical::<u64>(text).map(Self::from).ok_or_else(refused),
            Some((prefix, number)) => {
                Self::new(prefix, canonical(number).ok_or_else(refused)?).map_err(|_| refused())
            }
        }
    }
}

impl Serialize for IssueKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.plain() {
            Some(number) => serializer.serialize_u64(number),
            None => serializer.collect_str(self),
        }
    }
}

impl<'de> Deserialize<'de> for IssueKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Written;

        impl Visitor<'_> for Written {
            type Value = IssueKey;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an issue number, or a key such as \"ISS-123\"")
            }

            fn visit_u64<E: de::Error>(self, number: u64) -> Result<IssueKey, E> {
                Ok(IssueKey::from(number))
            }

            fn visit_str<E: de::Error>(self, text: &str) -> Result<IssueKey, E> {
                let key: IssueKey = text.parse().map_err(E::custom)?;
                match key.plain() {
                    Some(_) => Err(E::invalid_type(de::Unexpected::Str(text), &self)),
                    None => Ok(key),
                }
            }
        }

        deserializer.deserialize_any(Written)
    }
}
