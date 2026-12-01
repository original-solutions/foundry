use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(type = "string"))]
pub struct Hex(String);

impl Hex {
    pub fn of(bytes: &[u8]) -> Self {
        use fmt::Write;
        let mut text = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            let _ = write!(text, "{byte:02x}");
        }
        Self(text)
    }

    pub fn bytes(&self) -> Vec<u8> {
        self.0
            .as_bytes()
            .chunks(2)
            .map(|pair| (digit(pair[0]) << 4) | digit(pair[1]))
            .collect()
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

fn digit(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        _ => byte - b'A' + 10,
    }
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
}
