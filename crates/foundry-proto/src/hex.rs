use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(type = "string"))]
pub struct Hex(String);

impl Hex {
    pub fn of(bytes: &[u8]) -> Self {
        Self(encode(bytes))
    }

    pub fn bytes(&self) -> Vec<u8> {
        decode(&self.0).unwrap_or_default()
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

const DIGITS: &[u8; 16] = b"0123456789abcdef";

pub fn encode(bytes: &[u8]) -> String {
    let mut text = Vec::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        text.push(DIGITS[usize::from(byte >> 4)]);
        text.push(DIGITS[usize::from(byte & 0xf)]);
    }
    String::from_utf8(text).expect("hex digits are valid UTF-8")
}

#[inline]
const fn nibble(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

pub fn decode(text: &str) -> Option<Vec<u8>> {
    let (pairs, odd) = text.as_bytes().as_chunks::<2>();
    if !odd.is_empty() {
        return None;
    }
    let mut bytes = Vec::with_capacity(pairs.len());
    for &[high, low] in pairs {
        bytes.push(nibble(high)? << 4 | nibble(low)?);
    }
    Some(bytes)
}

impl fmt::Display for Hex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for Hex {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Hex {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        if text.len() % 2 != 0 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(serde::de::Error::custom(
                "the value is not hex: it needs two hex digits for each byte",
            ));
        }
        Ok(Self(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{assert_round_trip, parse_error};

    #[test]
    fn hex_of_bytes_is_lowercase_two_digits_a_byte_and_bytes_inverts_it() {
        let hex = Hex::of(b"\x00\xff");
        assert_eq!(hex.as_str(), "00ff");
        assert_eq!(hex.bytes(), b"\x00\xff");
        assert_eq!(hex.to_string(), "00ff");
        assert_eq!(Hex::of(&[0xab, 0x0c]).as_str(), "ab0c");
    }

    #[test]
    fn the_default_is_empty_and_holds_no_bytes() {
        let hex = Hex::default();
        assert!(hex.is_empty());
        assert!(hex.bytes().is_empty());
        assert!(!Hex::of(b"a").is_empty());
    }

    #[test]
    fn hex_is_written_as_the_bare_string_and_round_trips() {
        let hex = Hex::of(b"\x00\xff");
        assert_eq!(serde_json::to_string(&hex).unwrap(), r#""00ff""#);
        assert_round_trip(&hex);
        assert_round_trip(&Hex::default());
    }

    #[test]
    fn empty_lower_and_upper_case_digits_are_accepted() {
        for text in ["", "00ff", "ABCD", "aBcD"] {
            let hex: Hex = serde_json::from_str(&format!(r#""{text}""#)).expect(text);
            assert_eq!(hex.bytes().len() * 2, text.len());
        }
        let upper: Hex = serde_json::from_str(r#""ABCD""#).unwrap();
        assert_eq!(upper.bytes(), [0xab, 0xcd]);
    }

    #[test]
    fn a_non_hex_character_or_an_odd_length_is_refused_and_the_value_is_not_echoed() {
        for text in ["zz", "abc", "0g", "é1", "00 ff"] {
            let error = parse_error::<Hex>(&format!(r#""{text}""#));
            assert!(error.contains("not hex"), "{text}: {error}");
        }
        let long = "z".repeat(500);
        let error = parse_error::<Hex>(&format!(r#""{long}""#));
        assert!(!error.contains(&long), "{error}");
    }

    #[test]
    fn a_value_that_is_not_a_string_is_refused() {
        assert!(!parse_error::<Hex>("12").is_empty());
    }

    #[test]
    fn bytes_survive_hex_both_ways() {
        let every: Vec<u8> = (0..=255).collect();
        assert_eq!(decode(&encode(&every)).as_deref(), Some(&every[..]));
        assert_eq!(encode(b"\x00\x1b[0m"), "001b5b306d");
    }

    #[test]
    fn hex_that_is_odd_or_not_hex_is_refused() {
        assert_eq!(decode("abc"), None);
        assert_eq!(decode("zz"), None);
        for bad in [
            "//", "::", "@@", "GG", "gg", "0/", "0:", "0@", "0G", "0g", "\u{00e9}",
        ] {
            assert_eq!(decode(bad), None, "accepted {bad:?}");
        }
        assert_eq!(
            decode("0123456789ABCDEFabcdef").as_deref(),
            Some(
                &[
                    0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xab, 0xcd, 0xef
                ][..]
            )
        );
    }
}
