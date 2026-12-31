use std::path::Path;

use serde_json::{Map, Value};

pub const FILE: &str = "plugin.json";

const CONTRACT: u32 = 1;
const STAGE: &str = "review";
const MINUTES_MAX: u32 = 30;
const NAME_MAX: usize = 40;
const VERSION_MAX: usize = 64;
const SECRET_NAME_MAX: usize = 64;
const TAKEN: [&str; 2] = ["review-gate", "council"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub contract: u32,
    pub stage: String,
    pub run: Vec<String>,
    pub minutes: u32,
    pub network: bool,
    pub secrets: Vec<String>,
}

pub fn is_name(name: &str) -> bool {
    let plain = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    name.len() <= NAME_MAX
        && name.bytes().next().is_some_and(plain)
        && name.bytes().all(|byte| plain(byte) || byte == b'-')
        && !TAKEN.contains(&name)
}

pub fn is_secret_name(name: &str) -> bool {
    name.len() <= SECRET_NAME_MAX
        && name
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

impl Package {
    pub fn read(folder: &Path) -> Result<Self, String> {
        let path = folder.join(FILE);
        let unread = |error: std::io::Error| format!("{FILE}: cannot be read: {error}");
        if !std::fs::symlink_metadata(&path).map_err(unread)?.is_file() {
            return Err(format!("{FILE}: must be a file, not a link or a folder"));
        }
        Self::parse(&std::fs::read(&path).map_err(unread)?)
    }

    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let fields: Map<String, Value> = serde_json::from_slice(bytes)
            .map_err(|error| format!("{FILE}: must be one JSON object: {error}"))?;
        let field = |name: &str, rule: &str| -> Result<&Value, String> {
            fields
                .get(name)
                .ok_or_else(|| format!("{FILE}: {name}: is missing; it must be {rule}"))
        };
        let wrong = |name: &str, rule: &str| format!("{FILE}: {name}: must be {rule}");

        let rule = "lowercase letters, digits and -, starting with a letter or a digit, at most \
                    40 characters, and not review-gate or council";
        let name = field("name", rule)?
            .as_str()
            .filter(|name| is_name(name))
            .ok_or_else(|| wrong("name", rule))?;

        let rule = "1 to 64 visible ASCII characters with no space";
        let version = field("version", rule)?
            .as_str()
            .filter(|version| {
                (1..=VERSION_MAX).contains(&version.len())
                    && version.bytes().all(|byte| byte.is_ascii_graphic())
            })
            .ok_or_else(|| wrong("version", rule))?;

        let rule = "1, the only contract this foundryd runs";
        if field("contract", rule)?.as_u64() != Some(u64::from(CONTRACT)) {
            return Err(wrong("contract", rule));
        }

        let rule = "\"review\", the only stage a check runs at";
        if field("stage", rule)?.as_str() != Some(STAGE) {
            return Err(wrong("stage", rule));
        }

        let rule = "a list of the command and its arguments, with a command that is not empty";
        let run = strings(field("run", rule)?)
            .filter(|run| {
                run.first().is_some_and(|command| !command.is_empty())
                    && run.iter().all(|argument| !argument.contains('\0'))
            })
            .ok_or_else(|| wrong("run", rule))?;

        let rule = "a whole number from 1 to 30";
        let minutes = field("minutes", rule)?
            .as_u64()
            .and_then(|minutes| u32::try_from(minutes).ok())
            .filter(|minutes| (1..=MINUTES_MAX).contains(minutes))
            .ok_or_else(|| wrong("minutes", rule))?;

        let network = match fields.get("network") {
            None => false,
            Some(network) => network
                .as_bool()
                .ok_or_else(|| wrong("network", "true or false"))?,
        };

        let rule = "a list of names, each letters, digits and _, not starting with a digit, at \
                    most 64 characters, and named once";
        let secrets = strings(field("secrets", rule)?)
            .filter(|secrets| {
                secrets
                    .iter()
                    .enumerate()
                    .all(|(at, name)| is_secret_name(name) && !secrets[..at].contains(name))
            })
            .ok_or_else(|| wrong("secrets", rule))?;

        Ok(Self {
            name: name.to_owned(),
            version: version.to_owned(),
            contract: CONTRACT,
            stage: STAGE.to_owned(),
            run,
            minutes,
            network,
            secrets,
        })
    }
}

fn strings(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|item| item.as_str().map(str::to_owned))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn example() -> Value {
        json!({
            "name": "acme-security",
            "version": "1.2.0",
            "contract": 1,
            "stage": "review",
            "run": ["./check"],
            "minutes": 10,
            "network": true,
            "secrets": ["ACME_KEY"]
        })
    }

    fn read(value: &Value) -> Result<Package, String> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), value.to_string()).unwrap();
        Package::read(dir.path())
    }

    fn with(field: &str, value: Value) -> Result<Package, String> {
        let mut package = example();
        package[field] = value;
        read(&package)
    }

    #[test]
    fn the_specs_example_is_read() {
        assert_eq!(
            read(&example()).unwrap(),
            Package {
                name: "acme-security".into(),
                version: "1.2.0".into(),
                contract: 1,
                stage: "review".into(),
                run: vec!["./check".into()],
                minutes: 10,
                network: true,
                secrets: vec!["ACME_KEY".into()],
            }
        );
    }

    #[test]
    fn a_missing_field_is_refused_by_name_and_no_network_means_false() {
        for field in [
            "name", "version", "contract", "stage", "run", "minutes", "secrets",
        ] {
            let mut package = example();
            package.as_object_mut().unwrap().remove(field);
            let why = read(&package).unwrap_err();
            assert!(
                why.starts_with(&format!("plugin.json: {field}: is missing")),
                "{why}"
            );
        }
        let mut package = example();
        package.as_object_mut().unwrap().remove("network");
        assert!(!read(&package).unwrap().network);
    }

    #[test]
    fn a_wrong_field_is_refused_by_name() {
        for (field, value) in [
            ("name", json!(7)),
            ("version", json!("")),
            ("version", json!("1 2")),
            ("version", json!("1\u{1b}[2J")),
            ("version", json!("1".repeat(65))),
            ("contract", json!(2)),
            ("contract", json!(0)),
            ("contract", json!("1")),
            ("stage", json!("build")),
            ("stage", json!(["review"])),
            ("run", json!([])),
            ("run", json!([""])),
            ("run", json!(["a", 1])),
            ("run", json!(["a\0b"])),
            ("run", json!("./check")),
            ("minutes", json!(0)),
            ("minutes", json!(31)),
            ("minutes", json!(1.5)),
            ("minutes", json!(-1)),
            ("minutes", json!(4_294_967_297_u64)),
            ("network", json!("yes")),
            ("network", json!(null)),
            ("secrets", json!("ACME_KEY")),
            ("secrets", json!(["A:B"])),
            ("secrets", json!(["1A"])),
            ("secrets", json!([""])),
            ("secrets", json!(["A", "A"])),
            ("secrets", json!(["A".repeat(65)])),
        ] {
            let why = with(field, value.clone()).unwrap_err();
            assert!(
                why.starts_with(&format!("plugin.json: {field}: must be ")),
                "{value}: {why}"
            );
        }
    }

    #[test]
    fn the_ends_of_each_range_are_taken() {
        assert_eq!(with("minutes", json!(1)).unwrap().minutes, 1);
        assert_eq!(with("minutes", json!(30)).unwrap().minutes, 30);
        assert!(with("version", json!("1".repeat(64))).is_ok());
        assert!(with("secrets", json!([])).unwrap().secrets.is_empty());
        assert!(with("secrets", json!(["_a1", "B"])).is_ok());
        assert_eq!(
            with("run", json!(["sh", ""])).unwrap().run,
            ["sh".to_owned(), String::new()]
        );
    }

    #[test]
    fn a_name_is_forty_lowercase_letters_digits_and_dashes_and_no_builtin() {
        for name in ["a", "0", "a-", "acme-security", &"a".repeat(40)] {
            assert_eq!(with("name", json!(name)).unwrap().name, name);
        }
        for name in [
            "",
            "-a",
            "Acme",
            "a_b",
            "a.b",
            "a/b",
            "..",
            "a b",
            "\u{e9}",
            "review-gate",
            "council",
            &"a".repeat(41),
        ] {
            let why = with("name", json!(name)).unwrap_err();
            assert!(why.starts_with("plugin.json: name: must be "), "{why}");
        }
    }

    #[test]
    fn a_field_this_build_does_not_know_is_passed_over() {
        assert!(with("homepage", json!("x")).is_ok());
    }

    #[test]
    fn a_file_that_is_missing_a_link_or_no_object_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let refused = || Package::read(dir.path()).unwrap_err();
        assert!(refused().contains("cannot be read"));
        std::fs::write(dir.path().join("other"), example().to_string()).unwrap();
        std::os::unix::fs::symlink("other", &path).unwrap();
        assert!(refused().contains("must be a file"));
        std::fs::remove_file(&path).unwrap();
        for text in ["", "[]", "{", "{} {}"] {
            std::fs::write(&path, text).unwrap();
            assert!(refused().contains("must be one JSON object"), "{text}");
        }
    }
}
