use std::path::PathBuf;

use foundry_proto::factory::{POLL_SECONDS_MAX, POLL_SECONDS_MIN};
use foundry_proto::settings::{
    SKILL_DESCRIPTION_MAX, SKILL_MAX_BYTES, SKILL_MAX_FILES, SKILL_NAME_MAX,
};

use crate::api::files::MAX_FILE;
use crate::factory::pass::NO_SLOT;
use crate::secrets::LOGIN_MAX;
use crate::sessions::STUCK_AFTER;
use crate::skills::bundle::{NAME_FIELD, PREFIX_FIELD};

const REGENERATE: &str = "FOUNDRY_BLESS=1 cargo nextest run -p foundryd web_limits";

fn build() -> String {
    let constants: [(&str, u64); 10] = [
        (
            "SCROLLBACK_LINES",
            foundry_holder::scrollback::MAX_LINES as u64,
        ),
        ("MAX_FILE_BYTES", MAX_FILE as u64),
        ("STUCK_AFTER_SECONDS", STUCK_AFTER.as_secs()),
        ("POLL_SECONDS_MIN", u64::from(POLL_SECONDS_MIN)),
        ("POLL_SECONDS_MAX", u64::from(POLL_SECONDS_MAX)),
        ("SKILL_MAX_BYTES", SKILL_MAX_BYTES),
        ("SKILL_MAX_FILES", u64::from(SKILL_MAX_FILES)),
        ("SKILL_DESCRIPTION_MAX_CHARS", SKILL_DESCRIPTION_MAX as u64),
        ("USTAR_NAME_BYTES", NAME_FIELD as u64),
        ("USTAR_PREFIX_BYTES", PREFIX_FIELD as u64),
    ];
    let mut text = String::new();
    for (name, value) in constants {
        text.push_str(&format!("export const {name} = {value};\n"));
    }
    let pattern = format!("^[a-z0-9][a-z0-9-]{{0,{}}}$", SKILL_NAME_MAX - 1);
    text.push_str(&format!(
        "export const SKILL_NAME_PATTERN = {};\n",
        serde_json::to_string(&pattern).unwrap()
    ));
    let login = format!("^[A-Za-z0-9_-]{{1,{LOGIN_MAX}}}$");
    text.push_str(&format!(
        "export const LOGIN_PATTERN = {};\n",
        serde_json::to_string(&login).unwrap()
    ));
    text.push_str(&format!(
        "export const NO_RUN_SLOT = {};\n",
        serde_json::to_string(NO_SLOT).unwrap()
    ));
    text
}

fn path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../web/src/generated/limits.ts")
}

fn compare(expected: &str, file: Option<&str>) -> Result<(), String> {
    match file {
        Some(file) if file == expected => Ok(()),
        Some(_) => Err(format!(
            "web/src/generated/limits.ts is out of date with the daemon's constants; regenerate it with: {REGENERATE}"
        )),
        None => Err(format!(
            "web/src/generated/limits.ts is missing; write it with: {REGENERATE}"
        )),
    }
}

#[test]
fn the_committed_web_limits_are_what_the_daemon_enforces() {
    let expected = build();
    let path = path();
    if std::env::var_os("FOUNDRY_BLESS").is_some_and(|v| v == "1") {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &expected).unwrap();
        return;
    }
    let file = std::fs::read_to_string(&path).ok();
    if let Err(refusal) = compare(&expected, file.as_deref()) {
        panic!("{refusal}");
    }
}

#[test]
fn a_stale_or_missing_limits_file_fails_the_check() {
    let expected = build();
    assert_eq!(compare(&expected, Some(&expected)), Ok(()));
    let stale = expected.replace("MAX_FILE_BYTES = ", "MAX_FILE_BYTES = 1");
    let refusal = compare(&expected, Some(&stale)).unwrap_err();
    assert!(refusal.contains(REGENERATE), "{refusal}");
    let refusal = compare(&expected, None).unwrap_err();
    assert!(refusal.contains(REGENERATE), "{refusal}");
}

#[test]
fn the_skill_caps_name_pattern_and_ustar_lengths_reach_the_web() {
    let text = build();
    for line in [
        "export const SKILL_MAX_BYTES = 10485760;",
        "export const SKILL_MAX_FILES = 2000;",
        "export const SKILL_DESCRIPTION_MAX_CHARS = 1024;",
        "export const USTAR_NAME_BYTES = 100;",
        "export const USTAR_PREFIX_BYTES = 155;",
        "export const SKILL_NAME_PATTERN = \"^[a-z0-9][a-z0-9-]{0,63}$\";",
    ] {
        assert!(text.lines().any(|l| l == line), "{line} in {text}");
    }
}

#[test]
fn the_run_slot_wait_reason_reaches_the_web_as_the_pass_words_it() {
    let text = build();
    let line = format!(
        "export const NO_RUN_SLOT = {};",
        serde_json::to_string(NO_SLOT).unwrap()
    );
    assert!(text.lines().any(|l| l == line), "{line} in {text}");
    assert!(
        text.lines()
            .any(|l| l == "export const NO_RUN_SLOT = \"no run slot is free\";"),
        "{text}"
    );
}

#[test]
fn the_github_login_pattern_reaches_the_web_as_is_login_takes_it() {
    let text = build();
    assert!(
        text.lines()
            .any(|l| l == "export const LOGIN_PATTERN = \"^[A-Za-z0-9_-]{1,39}$\";"),
        "{text}"
    );
}
