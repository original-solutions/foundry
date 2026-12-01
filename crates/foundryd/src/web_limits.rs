use std::path::PathBuf;

use foundry_proto::factory::{POLL_SECONDS_MAX, POLL_SECONDS_MIN};

use crate::api::files::MAX_FILE;
use crate::sessions::STUCK_AFTER;

const REGENERATE: &str = "FOUNDRY_BLESS=1 cargo nextest run -p foundryd web_limits";

fn build() -> String {
    let constants: [(&str, u64); 5] = [
        (
            "SCROLLBACK_LINES",
            foundry_holder::scrollback::MAX_LINES as u64,
        ),
        ("MAX_FILE_BYTES", MAX_FILE as u64),
        ("STUCK_AFTER_SECONDS", STUCK_AFTER.as_secs()),
        ("POLL_SECONDS_MIN", u64::from(POLL_SECONDS_MIN)),
        ("POLL_SECONDS_MAX", u64::from(POLL_SECONDS_MAX)),
    ];
    let mut text = String::new();
    for (name, value) in constants {
        text.push_str(&format!("export const {name} = {value};\n"));
    }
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
