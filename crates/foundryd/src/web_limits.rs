use std::path::PathBuf;

use foundry_proto::factory::{
    ANTIGRAVITY_ACCOUNTS_OPEN, ANTIGRAVITY_SEATS_OPEN, FactorySettings, POLL_SECONDS_MAX,
    POLL_SECONDS_MIN,
};
use foundry_proto::messages::{
    ACCOUNTS_SINCE, AGENT_PROVIDERS_SINCE, ANTIGRAVITY_ACCOUNTS_SINCE, ANTIGRAVITY_SINCE,
    AWAY_SINCE, BUILDER_SINCE, COUNCIL_GATE_SINCE, COUNCIL_MEMBERS_SINCE, COUNCIL_SETTINGS_SINCE,
    DETAILED_SESSIONS_SINCE, DIRECTOR_SETTINGS_SINCE, DISMISSED_SINCE, FLEET_LIMITS_SINCE,
    GROK_SINCE, INSTALL_CLI_SINCE, INSTALL_GROK_SINCE, LEARNINGS_SINCE, LESSONS_SINCE,
    MACHINE_PAUSE_SINCE, MIN_PROTOCOL, MULTI_PROVIDER_SEATS_SINCE, PROJECT_DEFAULTS_SINCE,
    PROJECT_MODEL_SINCE, QUEUE_RECORD_SINCE, REVIEW_PERSONAS_SINCE, STORAGE_SINCE,
};
use foundry_proto::settings::{
    CouncilLens, DirectorSettings, EFFORTS, KNOWN_MODELS, Limits, Schedule,
};
use serde_json::{Value, json};

use crate::api::director_thread::MESSAGE_LIMIT;
use crate::api::files::MAX_FILE;
use crate::factory::director_thread::acts::MOST_ACTIONS;
use crate::factory::pass::NO_SLOT;
use crate::machine::SAMPLE_EVERY;
use crate::review_personas::BUILT_IN_NOT_YET;
use crate::secrets::service_tokens::{
    ACCOUNT_MAX, BITBUCKET_HOST, GITHUB_HOST, GITLAB_HOST, GITLAB_PREFIX, HOST_MAX, LABEL_MAX,
    SERVICE_PREFIX, is_service_token,
};
use crate::secrets::{LOGIN_MAX, LOGIN_RULE, is_login};
use crate::sessions::STUCK_AFTER;
use crate::sessions::claude::ARBITER_MODEL;
use crate::sync::OFFLINE_AFTER;

const REGENERATE: &str = "FOUNDRY_BLESS=1 cargo nextest run -p foundryd web_limits";

fn build() -> String {
    let login = format!("^[{}]{{1,{LOGIN_MAX}}}$", class_of(is_login));
    let constants: Vec<(&str, Option<&str>, Value)> = vec![
        (
            "SCROLLBACK_LINES",
            None,
            json!(foundry_holder::scrollback::MAX_LINES),
        ),
        ("MAX_FILE_BYTES", None, json!(MAX_FILE)),
        ("STUCK_AFTER_SECONDS", None, json!(STUCK_AFTER.as_secs())),
        ("POLL_SECONDS_MIN", None, json!(POLL_SECONDS_MIN)),
        ("POLL_SECONDS_MAX", None, json!(POLL_SECONDS_MAX)),
        (
            "EVENTS_SILENT_SECONDS",
            None,
            json!((SAMPLE_EVERY * 4).as_secs()),
        ),
        (
            "PEERS_BACK_SECONDS",
            None,
            json!((OFFLINE_AFTER * 2).as_secs()),
        ),
        ("NO_MAX_SESSIONS", None, json!(Limits::NO_MAX_SESSIONS)),
        ("NO_MIN_FREE_DISK", None, json!(Limits::NO_MIN_FREE_DISK.0)),
        ("LOGIN_PATTERN", None, json!(login)),
        ("LOGIN_RULE", None, json!(LOGIN_RULE)),
        (
            "SERVICE_ACCOUNT_PATTERN",
            None,
            json!(service_account_pattern()),
        ),
        ("SERVICE_ACCOUNT_RULE", None, json!(service_account_rule())),
        ("SERVICE_HOST_PATTERN", None, json!(service_host_pattern())),
        ("SERVICE_HOST_RULE", None, json!(service_host_rule())),
        ("NO_RUN_SLOT", None, json!(NO_SLOT)),
        ("BUILT_IN_NOT_YET", None, json!(BUILT_IN_NOT_YET)),
        (
            "NO_MAX_LOAD_PER_CORE",
            None,
            json!(Limits::NO_MAX_LOAD_PER_CORE),
        ),
        ("MIN_PROTOCOL", None, json!(MIN_PROTOCOL)),
        (
            "SCHEDULE_LIMIT_DEFAULT",
            None,
            json!(Schedule::DEFAULT_LIMIT_MINUTES),
        ),
        (
            "SCHEDULE_LIMIT_MIN",
            None,
            json!(Schedule::LIMIT_MINUTES.start()),
        ),
        (
            "SCHEDULE_LIMIT_MAX",
            None,
            json!(Schedule::LIMIT_MINUTES.end()),
        ),
        ("LESSONS_SINCE", None, json!(LESSONS_SINCE)),
        ("ACCOUNTS_SINCE", None, json!(ACCOUNTS_SINCE)),
        (
            "DIRECTOR_SETTINGS_SINCE",
            None,
            json!(DIRECTOR_SETTINGS_SINCE),
        ),
        ("LEARNINGS_SINCE", None, json!(LEARNINGS_SINCE)),
        ("MACHINE_PAUSE_SINCE", None, json!(MACHINE_PAUSE_SINCE)),
        (
            "COUNCIL_SETTINGS_SINCE",
            None,
            json!(COUNCIL_SETTINGS_SINCE),
        ),
        ("COUNCIL_MEMBERS_SINCE", None, json!(COUNCIL_MEMBERS_SINCE)),
        ("COUNCIL_GATE_SINCE", None, json!(COUNCIL_GATE_SINCE)),
        ("AWAY_SINCE", None, json!(AWAY_SINCE)),
        ("STORAGE_SINCE", None, json!(STORAGE_SINCE)),
        ("AGENT_PROVIDERS_SINCE", None, json!(AGENT_PROVIDERS_SINCE)),
        ("QUEUE_RECORD_SINCE", None, json!(QUEUE_RECORD_SINCE)),
        ("DISMISSED_SINCE", None, json!(DISMISSED_SINCE)),
        ("FLEET_LIMITS_SINCE", None, json!(FLEET_LIMITS_SINCE)),
        (
            "DETAILED_SESSIONS_SINCE",
            None,
            json!(DETAILED_SESSIONS_SINCE),
        ),
        ("REVIEW_PERSONAS_SINCE", None, json!(REVIEW_PERSONAS_SINCE)),
        ("INSTALL_CLI_SINCE", None, json!(INSTALL_CLI_SINCE)),
        ("INSTALL_GROK_SINCE", None, json!(INSTALL_GROK_SINCE)),
        ("ANTIGRAVITY_SINCE", None, json!(ANTIGRAVITY_SINCE)),
        (
            "ANTIGRAVITY_OLDEST_VERSION",
            None,
            json!(crate::antigravity::OLDEST_VERSION),
        ),
        (
            "ANTIGRAVITY_SEATS_OPEN",
            None,
            json!(ANTIGRAVITY_SEATS_OPEN),
        ),
        (
            "ANTIGRAVITY_ACCOUNTS_OPEN",
            None,
            json!(ANTIGRAVITY_ACCOUNTS_OPEN),
        ),
        (
            "ANTIGRAVITY_ACCOUNTS_SINCE",
            None,
            json!(ANTIGRAVITY_ACCOUNTS_SINCE),
        ),
        ("GROK_SINCE", None, json!(GROK_SINCE)),
        (
            "GROK_OLDEST_VERSION",
            None,
            json!(crate::grok_auth::OLDEST_VERSION),
        ),
        (
            "CLAUDE_OLDEST_VERSION",
            None,
            json!(crate::sessions::claude::OLDEST_PASSING.to_string()),
        ),
        (
            "MULTI_PROVIDER_SEATS_SINCE",
            None,
            json!(MULTI_PROVIDER_SEATS_SINCE),
        ),
        ("PROJECT_MODEL_SINCE", None, json!(PROJECT_MODEL_SINCE)),
        (
            "PROJECT_DEFAULTS_SINCE",
            None,
            json!(PROJECT_DEFAULTS_SINCE),
        ),
        ("BUILDER_SINCE", None, json!(BUILDER_SINCE)),
        ("COUNCIL_LENSES", None, json!(CouncilLens::ALL.len())),
        ("EFFORTS", None, json!(EFFORTS)),
        ("KNOWN_MODELS", None, json!(KNOWN_MODELS)),
        ("DIRECTOR_MODEL", None, json!(ARBITER_MODEL)),
        ("DIRECTOR_MESSAGE_LIMIT", None, json!(MESSAGE_LIMIT)),
        ("DIRECTOR_MOST_ACTIONS", None, json!(MOST_ACTIONS)),
        (
            "FACTORY_DEFAULTS",
            Some("FactorySettings"),
            json!(FactorySettings::default()),
        ),
        (
            "DIRECTOR_DEFAULTS",
            Some("DirectorSettings"),
            json!(DirectorSettings::default()),
        ),
    ];
    let mut text =
        String::from("import type { DirectorSettings, FactorySettings } from \"./wire\";\n");
    for (name, of, value) in constants {
        let of = of.map(|of| format!(": {of}")).unwrap_or_default();
        text.push_str(&format!("export const {name}{of} = {value};\n"));
    }
    text
}

fn service_account_rule() -> String {
    format!("letters, digits, -, _ and ., at most {ACCOUNT_MAX} characters")
}

fn service_host_rule() -> String {
    format!(
        "letters, digits and -, in parts joined by dots that neither start nor end with -, at most {LABEL_MAX} characters a part and {HOST_MAX} in all, and not {GITHUB_HOST}, {GITLAB_HOST} or {BITBUCKET_HOST}"
    )
}

fn service_account_pattern() -> String {
    let class = class_of(|c| is_service_token(&format!("{GITLAB_PREFIX}{c}")));
    format!("^[{class}]{{1,{ACCOUNT_MAX}}}$")
}

fn service_host_pattern() -> String {
    let edge = class_of(|c| is_service_token(&format!("{SERVICE_PREFIX}{c}")));
    let inner = class_of(|c| c != "." && is_service_token(&format!("{SERVICE_PREFIX}a{c}a")));
    let label = format!("[{edge}](?:[{inner}]{{0,{}}}[{edge}])?", LABEL_MAX - 2);
    let taken = [GITHUB_HOST, GITLAB_HOST, BITBUCKET_HOST]
        .map(|host| host.replace('.', "\\."))
        .join("|");
    format!("^(?=.{{1,{HOST_MAX}}}$)(?!(?:{taken})$){label}(?:\\.{label})*$")
}

fn class_of(takes: impl Fn(&str) -> bool) -> String {
    let taken: Vec<char> = (0..=127u8)
        .map(char::from)
        .filter(|c| takes(&c.to_string()))
        .collect();
    let atom = |c: char| match c {
        '\\' | ']' | '[' | '^' | '-' => format!("\\{c}"),
        c => c.to_string(),
    };
    let mut class = String::new();
    for run in taken.chunk_by(|a, b| u32::from(*a) + 1 == u32::from(*b)) {
        match run {
            [low, _, .., high] => class.push_str(&format!("{}-{}", atom(*low), atom(*high))),
            run => run.iter().for_each(|c| class.push_str(&atom(*c))),
        }
    }
    class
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
fn the_skill_upload_caps_name_pattern_and_ustar_lengths_leave_the_web() {
    let text = build();
    for name in [
        "SKILL_MAX_BYTES",
        "SKILL_MAX_FILES",
        "SKILL_DESCRIPTION_MAX_CHARS",
        "USTAR_NAME_BYTES",
        "USTAR_PREFIX_BYTES",
        "SKILL_NAME_PATTERN",
    ] {
        let line = format!("export const {name} = ");
        assert!(
            !text.lines().any(|l| l.starts_with(&line)),
            "{name} in {text}"
        );
    }
}

#[test]
fn the_built_in_reviews_refusal_reaches_the_web_as_the_daemon_words_it() {
    let text = build();
    let line = "export const BUILT_IN_NOT_YET = \"The built-in review cannot be turned on in this version yet.\";";
    assert!(text.lines().any(|l| l == line), "{line} in {text}");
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
fn the_events_silence_window_reaches_the_web_as_four_sample_periods() {
    let text = build();
    assert!(
        text.lines()
            .any(|l| l == "export const EVENTS_SILENT_SECONDS = 20;"),
        "{text}"
    );
}

#[test]
fn the_github_login_pattern_reaches_the_web_as_is_login_takes_it() {
    let text = build();
    assert!(
        text.lines()
            .any(|l| l == "export const LOGIN_PATTERN = \"^[\\\\-0-9A-Z_a-z]{1,39}$\";"),
        "{text}"
    );
}

#[test]
fn the_no_limit_values_of_a_machine_limit_reach_the_web() {
    let text = build();
    for line in [
        "export const NO_MAX_SESSIONS = 4294967295;",
        "export const NO_MAX_LOAD_PER_CORE = 1.7976931348623157e+308;",
        "export const NO_MIN_FREE_DISK = 0;",
    ] {
        assert!(text.lines().any(|l| l == line), "{line} in {text}");
    }
}

mod known_efforts {
    use super::build;

    #[test]
    fn the_effort_and_model_lists_reach_the_web_in_order() {
        let text = build();
        for line in [
            "export const EFFORTS = [\"low\",\"medium\",\"high\",\"xhigh\",\"max\"];",
            "export const KNOWN_MODELS = [\"opus\",\"sonnet\",\"haiku\",\"fable\",\"claude-opus-5-6\",\"claude-opus-5-5\",\"claude-sonnet-5-6\",\"claude-sonnet-5-5\",\"claude-haiku-5-5\",\"claude-haiku-4-5-20251001\",\"claude-fable-5-2\",\"claude-fable-5-1\"];",
        ] {
            assert!(text.lines().any(|l| l == line), "{line} in {text}");
        }
    }
}

mod login_pattern {
    use super::build;
    use crate::secrets::{LOGIN_RULE, is_login};

    fn emitted(text: &str, name: &str) -> String {
        let prefix = format!("export const {name} = ");
        let line = text
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .unwrap_or_else(|| panic!("{name} in {text}"));
        serde_json::from_str(line.strip_suffix(';').unwrap()).unwrap()
    }

    fn class_and_max(pattern: &str) -> (Vec<(char, char)>, usize) {
        let rest = pattern.strip_prefix("^[").expect(pattern);
        let (class, tail) = rest.split_once("]{1,").expect(pattern);
        let max = tail.strip_suffix("}$").expect(pattern).parse().unwrap();
        let mut atoms = Vec::new();
        let mut chars = class.chars().peekable();
        while let Some(c) = chars.next() {
            let low = if c == '\\' { chars.next().unwrap() } else { c };
            let mut ahead = chars.clone();
            if ahead.next() == Some('-') && ahead.peek().is_some() {
                chars.next();
                let high = match chars.next().unwrap() {
                    '\\' => chars.next().unwrap(),
                    high => high,
                };
                atoms.push((low, high));
            } else {
                atoms.push((low, low));
            }
        }
        (atoms, max)
    }

    fn matches(pattern: &str, text: &str) -> bool {
        let (class, max) = class_and_max(pattern);
        let count = text.encode_utf16().count();
        (1..=max).contains(&count)
            && text
                .chars()
                .all(|c| class.iter().any(|&(low, high)| (low..=high).contains(&c)))
    }

    #[test]
    fn the_web_login_pattern_answers_as_is_login_for_every_character_and_each_sample() {
        let pattern = emitted(&build(), "LOGIN_PATTERN");
        for c in (0..=u32::from(char::MAX)).filter_map(char::from_u32) {
            let text = c.to_string();
            assert_eq!(
                matches(&pattern, &text),
                is_login(&text),
                "{c:?} in {pattern}"
            );
        }
        let samples = [
            String::new(),
            "octo_acme".to_string(),
            "Fm.User".to_string(),
            "a b".to_string(),
            "é_a".to_string(),
            "a__b".to_string(),
            "-a_".to_string(),
            "a".repeat(39),
            "a".repeat(40),
            "_".repeat(39),
            "é".repeat(20),
        ];
        for sample in samples {
            assert_eq!(
                matches(&pattern, &sample),
                is_login(&sample),
                "{sample:?} in {pattern}"
            );
        }
    }

    #[test]
    fn the_login_rule_reaches_the_web_in_the_daemon_words() {
        assert_eq!(emitted(&build(), "LOGIN_RULE"), LOGIN_RULE);
    }
}

mod service_patterns {
    use super::build;
    use crate::secrets::is_service_token;

    fn names(kind: &str, answer: &str) -> Vec<String> {
        let table: serde_json::Value =
            serde_json::from_str(include_str!("../../../web/src/service_name_cases.json")).unwrap();
        serde_json::from_value(table[kind][answer].clone()).unwrap()
    }

    #[test]
    fn the_service_patterns_reach_the_web_as_the_daemon_rule_has_them() {
        let text = build();
        for line in [
            r#"export const SERVICE_ACCOUNT_PATTERN = "^[\\-.0-9_a-z]{1,255}$";"#,
            r#"export const SERVICE_HOST_PATTERN = "^(?=.{1,253}$)(?!(?:github\\.com|gitlab\\.com|bitbucket\\.org)$)[0-9a-z](?:[\\-0-9a-z]{0,61}[0-9a-z])?(?:\\.[0-9a-z](?:[\\-0-9a-z]{0,61}[0-9a-z])?)*$";"#,
        ] {
            assert!(text.lines().any(|l| l == line), "{line} in {text}");
        }
    }

    #[test]
    fn the_names_the_web_checks_its_patterns_with_are_answered_by_the_daemon_alike() {
        for (kind, prefixes) in [
            ("account", &["gitlab:", "bitbucket:"][..]),
            ("host", &["service:"][..]),
        ] {
            for prefix in prefixes {
                for (answer, taken) in [("taken", true), ("refused", false)] {
                    for name in names(kind, answer) {
                        assert_eq!(
                            is_service_token(&format!("{prefix}{name}")),
                            taken,
                            "{prefix}{name:?}"
                        );
                    }
                }
            }
        }
    }
}

mod settings_defaults {
    use super::{build, path};
    use foundry_proto::factory::FactorySettings;
    use foundry_proto::settings::DirectorSettings;

    fn emitted(text: &str, name: &str, of: &str) -> serde_json::Value {
        let prefix = format!("export const {name}: {of} = ");
        let line = text
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .unwrap_or_else(|| panic!("{name} in {text}"));
        serde_json::from_str(line.strip_suffix(';').unwrap()).unwrap()
    }

    fn committed() -> String {
        std::fs::read_to_string(path()).unwrap()
    }

    #[test]
    fn the_committed_factory_defaults_are_the_daemon_factory_defaults() {
        let value = emitted(&committed(), "FACTORY_DEFAULTS", "FactorySettings");
        let read: FactorySettings = serde_json::from_value(value).unwrap();
        assert_eq!(read, FactorySettings::default());
        assert_eq!(
            emitted(&build(), "FACTORY_DEFAULTS", "FactorySettings"),
            serde_json::to_value(FactorySettings::default()).unwrap()
        );
    }

    #[test]
    fn the_committed_director_defaults_are_the_daemon_director_defaults() {
        let value = emitted(&committed(), "DIRECTOR_DEFAULTS", "DirectorSettings");
        let read: DirectorSettings = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(read, DirectorSettings::default());
        assert_eq!(value["disputed_finding"], "off");
        assert_eq!(
            emitted(&build(), "DIRECTOR_DEFAULTS", "DirectorSettings"),
            serde_json::to_value(DirectorSettings::default()).unwrap()
        );
    }

    #[test]
    fn a_default_the_file_disagrees_with_is_caught() {
        let stale = committed().replace("\"max_runs\":3", "\"max_runs\":4");
        let value = emitted(&stale, "FACTORY_DEFAULTS", "FactorySettings");
        let read: FactorySettings = serde_json::from_value(value).unwrap();
        assert_ne!(read, FactorySettings::default());
    }

    #[test]
    fn the_defaults_take_their_types_from_the_wire() {
        assert!(
            build()
                .lines()
                .any(|l| l == "import type { DirectorSettings, FactorySettings } from \"./wire\";"),
            "{}",
            build()
        );
    }
}

mod setting_access {
    use super::build;
    use foundry_proto::settings::Family;

    fn constant(family: Family) -> &'static str {
        match family {
            Family::Factory | Family::Host | Family::Schedule | Family::Skill => "MIN_PROTOCOL",
            Family::Lesson => "LESSONS_SINCE",
            Family::Account => "ACCOUNTS_SINCE",
            Family::Director => "DIRECTOR_SETTINGS_SINCE",
            Family::Learning => "LEARNINGS_SINCE",
            Family::Pause => "MACHINE_PAUSE_SINCE",
            Family::Council => "COUNCIL_SETTINGS_SINCE",
            Family::Away => "AWAY_SINCE",
            Family::Codex => "AGENT_PROVIDERS_SINCE",
            Family::Queue => "QUEUE_RECORD_SINCE",
            Family::Dismissed => "DISMISSED_SINCE",
            Family::FleetLimits => "FLEET_LIMITS_SINCE",
            Family::DetailedSessions => "DETAILED_SESSIONS_SINCE",
            Family::ReviewGate => "REVIEW_PERSONAS_SINCE",
        }
    }

    #[test]
    fn each_family_since_reaches_the_web_under_its_protocol_name() {
        let text = build();
        for family in Family::ALL {
            let line = format!("export const {} = {};", constant(family), family.since());
            assert!(text.lines().any(|l| l == line), "{line} in {text}");
        }
    }
}

mod the_director_model {
    use super::*;

    #[test]
    fn the_model_a_director_session_starts_on_reaches_the_web() {
        let line = format!("export const DIRECTOR_MODEL = \"{ARBITER_MODEL}\";\n");
        assert!(build().contains(&line), "{}", build());
    }

    #[test]
    fn the_longest_message_to_the_director_reaches_the_web() {
        let line = "export const DIRECTOR_MESSAGE_LIMIT = 8000;\n";
        assert!(build().contains(line), "{}", build());
    }
}

#[test]
fn the_web_reads_the_protocol_codex_needs() {
    let written = build();
    let line = format!("export const AGENT_PROVIDERS_SINCE = {AGENT_PROVIDERS_SINCE};\n");
    assert!(written.contains(&line), "{line} in {written}");
}

mod install_cli {
    use super::*;

    #[test]
    fn the_web_reads_the_protocol_a_machine_needs_to_install_a_cli() {
        let written = build();
        let line = format!("export const INSTALL_CLI_SINCE = {INSTALL_CLI_SINCE};\n");
        assert!(written.contains(&line), "{line} in {written}");
    }
}

mod install_grok {
    use super::*;

    #[test]
    fn the_web_reads_the_protocol_a_machine_needs_to_install_grok() {
        let written = build();
        let line = format!("export const INSTALL_GROK_SINCE = {INSTALL_GROK_SINCE};\n");
        assert!(written.contains(&line), "{line} in {written}");
    }
}

mod grok {
    use super::*;

    #[test]
    fn the_web_reads_the_protocol_grok_needs() {
        let written = build();
        let line = format!("export const GROK_SINCE = {GROK_SINCE};\n");
        assert!(written.contains(&line), "{line} in {written}");
    }

    #[test]
    fn the_web_reads_the_oldest_claude_code_version_the_daemon_takes() {
        let written = build();
        let line = format!(
            "export const CLAUDE_OLDEST_VERSION = \"{}\";\n",
            crate::sessions::claude::OLDEST_PASSING
        );
        assert!(written.contains(&line), "{line} in {written}");
    }

    #[test]
    fn the_web_reads_the_oldest_grok_version_the_daemon_takes() {
        let written = build();
        let line = format!(
            "export const GROK_OLDEST_VERSION = \"{}\";\n",
            crate::grok_auth::OLDEST_VERSION
        );
        assert!(written.contains(&line), "{line} in {written}");
    }
}

mod antigravity {
    use super::*;

    #[test]
    fn the_web_reads_the_protocol_antigravity_needs() {
        let written = build();
        let line = format!("export const ANTIGRAVITY_SINCE = {ANTIGRAVITY_SINCE};\n");
        assert!(written.contains(&line), "{line} in {written}");
    }

    #[test]
    fn the_web_reads_the_oldest_antigravity_version_the_daemon_takes() {
        let written = build();
        let line = format!(
            "export const ANTIGRAVITY_OLDEST_VERSION = \"{}\";\n",
            crate::antigravity::OLDEST_VERSION
        );
        assert!(written.contains(&line), "{line} in {written}");
    }
}

mod antigravity_accounts {
    use super::*;

    #[test]
    fn the_web_reads_that_added_accounts_are_shut_and_the_protocol_they_need() {
        let written = build();
        for line in [
            "export const ANTIGRAVITY_ACCOUNTS_OPEN = false;\n".to_owned(),
            format!("export const ANTIGRAVITY_ACCOUNTS_SINCE = {ANTIGRAVITY_ACCOUNTS_SINCE};\n"),
        ] {
            assert!(written.contains(&line), "{line} in {written}");
        }
    }
}

mod multi_provider_seats {
    use super::*;

    #[test]
    fn the_web_reads_that_antigravity_seats_are_shut_and_the_protocol_seats_need() {
        let written = build();
        for line in [
            "export const ANTIGRAVITY_SEATS_OPEN = false;\n".to_owned(),
            format!("export const MULTI_PROVIDER_SEATS_SINCE = {MULTI_PROVIDER_SEATS_SINCE};\n"),
        ] {
            assert!(written.contains(&line), "{line} in {written}");
        }
    }
}

mod council_gate {
    use super::*;

    #[test]
    fn the_web_reads_the_protocol_the_councils_gate_and_lenses_need() {
        let line = format!("export const COUNCIL_GATE_SINCE = {COUNCIL_GATE_SINCE};\n");
        let written = build();
        assert!(written.contains(&line), "{line} in {written}");
    }
}
