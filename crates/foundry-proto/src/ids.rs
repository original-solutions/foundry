use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

macro_rules! uuid_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        #[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(type = "string"))]
        pub struct $name(pub Uuid);

        impl $name {
            pub fn random() -> Self {
                Self(Uuid::new_v4())
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

uuid_id!(MachineId);
uuid_id!(ProjectId);
uuid_id!(ScheduleId);
uuid_id!(SkillId);
uuid_id!(WorkspaceId);
uuid_id!(TerminalId);
uuid_id!(SessionId);
uuid_id!(AccountId);
uuid_id!(ConnectionId);
uuid_id!(LensId);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(type = "string"))]
pub struct LessonId(pub [u8; 16]);

impl fmt::Display for LessonId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&crate::hex::encode(&self.0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotALessonId;

impl fmt::Display for NotALessonId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a lesson id is 32 lowercase hex characters")
    }
}

impl std::error::Error for NotALessonId {}

impl FromStr for LessonId {
    type Err = NotALessonId;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let digits = text.as_bytes();
        if digits.len() != 32 {
            return Err(NotALessonId);
        }
        let digit = |byte: u8| match byte {
            b'0'..=b'9' => Ok(byte - b'0'),
            b'a'..=b'f' => Ok(byte - b'a' + 10),
            _ => Err(NotALessonId),
        };
        let mut id = [0u8; 16];
        for (at, byte) in id.iter_mut().enumerate() {
            *byte = digit(digits[2 * at])? << 4 | digit(digits[2 * at + 1])?;
        }
        Ok(Self(id))
    }
}

impl Serialize for LessonId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for LessonId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{assert_round_trip, parse_error};

    const UUID: &str = "67e55044-10b1-426f-9247-bb680e5fe0c8";

    #[test]
    fn every_id_round_trips() {
        assert_round_trip(&MachineId::random());
        assert_round_trip(&ProjectId::random());
        assert_round_trip(&ScheduleId::random());
        assert_round_trip(&SkillId::random());
        assert_round_trip(&WorkspaceId::random());
        assert_round_trip(&TerminalId::random());
        assert_round_trip(&SessionId::random());
    }

    #[test]
    fn an_id_is_a_plain_uuid_string() {
        let id: MachineId = serde_json::from_str(&format!("\"{UUID}\"")).unwrap();
        assert_eq!(serde_json::to_string(&id).unwrap(), format!("\"{UUID}\""));
        assert_eq!(id.to_string(), UUID);
    }

    #[test]
    fn a_skill_id_is_a_plain_uuid_string_and_differs_from_the_next() {
        let id: SkillId = serde_json::from_str(&format!("\"{UUID}\"")).unwrap();
        assert_eq!(id.to_string(), UUID);
        assert_ne!(SkillId::random(), SkillId::random());
    }

    #[test]
    fn a_schedule_id_is_a_plain_uuid_string_and_differs_from_the_next() {
        let id: ScheduleId = serde_json::from_str(&format!("\"{UUID}\"")).unwrap();
        assert_eq!(serde_json::to_string(&id).unwrap(), format!("\"{UUID}\""));
        assert_eq!(id.to_string(), UUID);
        assert_ne!(ScheduleId::random(), ScheduleId::random());
    }

    #[test]
    fn random_ids_differ() {
        assert_ne!(SessionId::random(), SessionId::random());
    }

    #[test]
    fn a_string_that_is_not_a_uuid_is_refused() {
        parse_error::<WorkspaceId>("\"not-a-uuid\"");
    }

    mod lesson_setting {
        use super::*;

        const HEX: &str = "00112233445566778899aabbccddeeff";

        #[test]
        fn a_lesson_id_is_shown_and_written_as_32_lowercase_hex_characters() {
            let id = LessonId([
                0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
                0xee, 0xff,
            ]);
            assert_eq!(id.to_string(), HEX);
            assert_eq!(serde_json::to_string(&id).unwrap(), format!("\"{HEX}\""));
            assert_eq!(HEX.parse::<LessonId>().unwrap(), id);
            assert_eq!(
                serde_json::from_str::<LessonId>(&format!("\"{HEX}\"")).unwrap(),
                id
            );
            assert_round_trip(&id);
            assert_eq!(LessonId([0; 16]).to_string(), "0".repeat(32));
            assert_eq!(LessonId([255; 16]).to_string(), "f".repeat(32));
        }

        #[test]
        fn a_lesson_id_is_a_json_map_key_and_orders_by_its_bytes() {
            let low = LessonId([1; 16]);
            let high = LessonId([2; 16]);
            let map: std::collections::BTreeMap<LessonId, u8> = [(high, 2), (low, 1)].into();
            let json = serde_json::to_string(&map).unwrap();
            assert_eq!(json, format!("{{\"{low}\":1,\"{high}\":2}}"));
            let read: std::collections::BTreeMap<LessonId, u8> =
                serde_json::from_str(&json).unwrap();
            assert_eq!(read, map);
            assert!(low < high);
        }

        #[test]
        fn a_lesson_id_parses_only_32_lowercase_hex_characters() {
            for bad in [
                "",
                "0",
                &HEX[..31],
                &format!("{HEX}0"),
                &HEX.to_uppercase(),
                "00112233445566778899aabbccddeeFf",
                "g0112233445566778899aabbccddeeff",
                "00112233-4455-6677-8899-aabbccddeeff",
                " 00112233445566778899aabbccddeeff",
                "+0112233445566778899aabbccddeeff",
                "0x112233445566778899aabbccddeeff",
                "\u{e9}0112233445566778899aabbccddeef",
            ] {
                assert!(bad.parse::<LessonId>().is_err(), "{bad:?}");
                assert!(
                    serde_json::from_str::<LessonId>(&format!("{bad:?}")).is_err(),
                    "{bad:?}"
                );
            }
        }
    }
}
