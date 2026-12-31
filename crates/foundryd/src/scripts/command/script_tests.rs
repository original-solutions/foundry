use std::path::Path;

use super::*;
use crate::checks::kept::tests::{add_package, package};
use crate::scripts::package::tests::{add_script, script};
use crate::secrets::MemorySecrets;

const SANDBOX: &str =
    "This script runs as you, with no sandbox. It can read and change anything you can.";

struct Case {
    home: tempfile::TempDir,
    source: tempfile::TempDir,
    secrets: MemorySecrets,
}

fn case() -> Case {
    let source = tempfile::tempdir().unwrap();
    script(source.path(), "acme", "1.2.0");
    Case {
        home: tempfile::tempdir().unwrap(),
        source,
        secrets: MemorySecrets::default(),
    }
}

impl Case {
    fn add(&self, folder: &Path, answer: &str) -> (Result<(), String>, String) {
        let mut out = Vec::new();
        let done = add(
            self.home.path(),
            &self.secrets,
            folder,
            false,
            &mut answer.as_bytes(),
            &mut out,
        );
        (done, String::from_utf8(out).unwrap())
    }

    fn list(&self) -> String {
        let mut out = Vec::new();
        list(self.home.path(), &self.secrets, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    fn remove(&self, name: &str) -> (Result<(), String>, String) {
        let mut out = Vec::new();
        let done = remove(
            self.home.path(),
            &self.secrets,
            name,
            false,
            &mut "y\n".as_bytes(),
            &mut out,
        );
        (done, String::from_utf8(out).unwrap())
    }
}

#[test]
fn add_shows_the_script_and_that_it_has_no_sandbox_and_keeps_it_only_after_a_yes() {
    let case = case();
    let (done, out) = case.add(case.source.path(), "n\n");
    assert_eq!(done, Err("nothing was kept".to_owned()));
    for shown in [
        "name: acme\n",
        "version: 1.2.0\n",
        "command: \"./main.py\"\n",
        "secrets: PREVIEW_KEY\n",
        SANDBOX,
        "Keep this script on this machine? [y/N] ",
    ] {
        assert!(out.contains(shown), "{shown} in {out}");
    }
    assert!(!out.contains("network"), "{out}");
    assert!(!case.home.path().join("scripts").exists());

    let (done, out) = case.add(case.source.path(), "y\n");
    assert_eq!(done, Ok(()));
    assert!(out.contains("acme 1.2.0 is kept as "), "{out}");
    assert!(
        out.ends_with("set PREVIEW_KEY with `foundryd secret set plugin:acme:PREVIEW_KEY`\n"),
        "{out}"
    );
    let (done, out) = case.add(case.source.path(), "");
    assert_eq!(done, Ok(()));
    assert!(out.starts_with("acme 1.2.0 is already kept as "), "{out}");
}

#[test]
fn a_name_the_other_kind_has_is_refused_before_anything_is_asked() {
    let case = case();
    add_package(case.home.path(), "acme", "1");
    let (done, out) = case.add(case.source.path(), "y\n");
    assert!(
        done.unwrap_err()
            .starts_with("a check named acme is already kept")
    );
    assert_eq!(out, "");

    add_script(case.home.path(), "other", "1");
    let source = tempfile::tempdir().unwrap();
    package(source.path(), "other", "1");
    let (done, out) = case.add(source.path(), "y\n");
    assert!(
        done.unwrap_err()
            .starts_with("a script named other is already kept")
    );
    assert_eq!(out, "");
}

#[test]
fn another_kind_is_refused_by_name() {
    let case = case();
    for kind in ["\"tracker\"", "1", "null"] {
        std::fs::write(
            case.source.path().join("plugin.json"),
            format!("{{\"kind\": {kind}, \"name\": \"acme\"}}"),
        )
        .unwrap();
        let (done, _) = case.add(case.source.path(), "y\n");
        assert_eq!(
            done,
            Err("plugin.json: kind: must be \"script\", or left out for a check".to_owned())
        );
    }
}

#[test]
fn list_says_which_is_a_script_and_which_a_check() {
    let case = case();
    let first = add_script(case.home.path(), "acme", "1");
    let expected = format!(
        "scripts:\nacme 1 {}\n  PREVIEW_KEY: not set\n",
        first.digest
    );
    assert_eq!(case.list(), expected);

    let check = add_package(case.home.path(), "lint", "2");
    case.secrets.set("plugin:acme:PREVIEW_KEY", "v").unwrap();
    let expected = format!(
        "checks:\nlint 2 {}\n  ACME_KEY: not set\n\nscripts:\nacme 1 {}\n  PREVIEW_KEY: set\n",
        check.digest, first.digest
    );
    assert_eq!(case.list(), expected);
}

#[test]
fn remove_takes_every_digest_of_a_script_and_its_secrets() {
    let case = case();
    add_script(case.home.path(), "acme", "1");
    add_script(case.home.path(), "acme", "2");
    case.secrets.set("plugin:acme:PREVIEW_KEY", "v").unwrap();
    case.secrets.set("plugin:other:PREVIEW_KEY", "v").unwrap();
    let (done, out) = case.remove("acme");
    assert_eq!(done, Ok(()));
    assert!(
        out.starts_with("acme: 2 kept, 1 of its secrets set\n"),
        "{out}"
    );
    assert!(out.ends_with("acme is removed\n"), "{out}");
    assert!(!case.home.path().join("scripts/acme").exists());
    assert_eq!(case.secrets.names().unwrap(), ["plugin:other:PREVIEW_KEY"]);
    let (done, _) = case.remove("acme");
    assert_eq!(
        done,
        Err("no check of that name, and no script, is kept on this machine".to_owned())
    );
}
