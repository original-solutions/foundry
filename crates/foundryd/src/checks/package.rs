use std::path::Path;

use serde_json::Value;

use foundry_proto::factory::{CheckSecret, HeldCheck};

use super::fields::{Fields, owned};
use super::kept::{CHECKS, Packaged, Shelf};

pub const FILE: &str = "plugin.json";

pub const CONTRACT: u32 = 1;
pub(super) const STAGE: &str = "review";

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

impl Package {
    pub fn read(folder: &Path) -> Result<Self, String> {
        Self::parse(&manifest_in(folder)?)
    }

    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, String> {
        let fields = Fields::of_file(FILE, bytes)?;
        if fields.get("kind").is_some() {
            return Err(fields.wrong("kind", "\"script\", or left out for a check"));
        }
        Ok(Self {
            name: fields.name()?,
            version: fields.version()?,
            contract: fields.contract(CONTRACT)?,
            stage: fields.needed(
                "stage",
                "\"review\", the only stage a check runs at",
                |value| owned(value, |stage| stage == STAGE),
            )?,
            run: fields.run()?,
            minutes: fields.minutes_needed()?,
            network: fields
                .given("network", "true or false", Value::as_bool)?
                .unwrap_or_default(),
            secrets: fields.secrets_needed()?,
        })
    }
}

impl Packaged for Package {
    const SHELF: Shelf = CHECKS;
    type Held = HeldCheck;

    fn read(folder: &Path) -> Result<Self, String> {
        Self::read(folder)
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn version(&self) -> &str {
        &self.version
    }

    fn run(&self) -> &[String] {
        &self.run
    }

    fn secrets(&self) -> &[String] {
        &self.secrets
    }

    fn held(self, digest: String, secrets: Vec<CheckSecret>) -> HeldCheck {
        HeldCheck {
            name: self.name,
            version: self.version,
            digest,
            minutes: self.minutes,
            network: self.network,
            secrets,
        }
    }
}

pub(crate) fn manifest_in(folder: &Path) -> Result<Vec<u8>, String> {
    let path = folder.join(FILE);
    let unread = |error: std::io::Error| format!("{FILE}: cannot be read: {error}");
    if !std::fs::symlink_metadata(&path).map_err(unread)?.is_file() {
        return Err(format!("{FILE}: must be a file, not a link or a folder"));
    }
    std::fs::read(&path).map_err(unread)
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

    #[test]
    fn a_folder_that_names_a_kind_is_not_a_check() {
        for kind in [json!("script"), json!("check"), json!("theme"), json!(null)] {
            let refused = with("kind", kind).unwrap_err();
            assert!(refused.starts_with("plugin.json: kind: "), "{refused}");
        }
    }
}
