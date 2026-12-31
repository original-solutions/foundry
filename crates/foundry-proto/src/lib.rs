pub mod away;
pub mod director_thread;
pub mod factory;
pub mod hex;
pub mod ids;
pub mod messages;
pub mod record;
pub mod script;
pub mod settings;
pub mod state;
pub mod tracker;
pub mod units;
#[cfg(test)]
mod wire_ts;

pub(crate) fn serialize_finite<S: serde::Serializer>(value: &f64, s: S) -> Result<S::Ok, S::Error> {
    if value.is_finite() {
        s.serialize_f64(*value)
    } else {
        Err(serde::ser::Error::custom(format!(
            "{value} cannot be sent: JSON has no non-finite numbers"
        )))
    }
}

#[cfg(test)]
pub(crate) fn assert_round_trip<T>(value: &T)
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let json = serde_json::to_string(value).expect("serializes");
    let back: T = serde_json::from_str(&json).expect("deserializes");
    assert_eq!(&back, value, "round trip through {json}");
}

#[cfg(test)]
pub(crate) fn parse_error<T>(json: &str) -> String
where
    T: serde::de::DeserializeOwned + std::fmt::Debug,
{
    serde_json::from_str::<T>(json)
        .expect_err("should not parse")
        .to_string()
}
