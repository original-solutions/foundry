use serde_json::{Value, json};

use super::*;

const PATH: &str = "/var/lib/foundry/sessions/5f.prompt.md";

fn typed(prompt: &str) -> FirstTyped {
    first_typed(prompt, Path::new(PATH)).unwrap()
}

fn line_of(prompt: &str) -> String {
    line_with(prompt, PATH)
}

fn line_with(prompt: &str, path: &str) -> String {
    match first_typed(prompt, Path::new(path)).unwrap() {
        FirstTyped::ThroughFile { line, body } => {
            assert_eq!(body, prompt);
            line
        }
        FirstTyped::AsIs => panic!("typed as it is: {prompt:?}"),
    }
}

fn head_of(prompt: &str) -> String {
    let line = line_of(prompt);
    let tail = format!("{READ_FIRST}{PATH}");
    line.strip_suffix(&tail)
        .unwrap_or_else(|| panic!("{line:?} does not end in the path"))
        .to_owned()
}

fn long(start: &str) -> String {
    let lines: Vec<String> = (0..40)
        .map(|n| format!("line {n:02} {}", "x".repeat(40)))
        .collect();
    format!("{start}\n{}", lines.join("\n"))
}

#[test]
fn a_skill_prompt_that_fits_is_typed_as_it_is() {
    let fits = format!("/x {}", "a".repeat(497));
    assert_eq!(fits.chars().count(), 500);
    let wide = format!("/x {}", "é".repeat(497));
    assert_eq!(wide.chars().count(), 500);
    for prompt in ["/x", "/x short args", fits.as_str(), wide.as_str()] {
        assert_eq!(typed(prompt), FirstTyped::AsIs, "{prompt:?}");
    }
}

#[test]
fn a_skill_prompt_too_long_or_on_more_than_one_line_goes_through_a_file() {
    let over = format!("/x {}", "a".repeat(498));
    assert_eq!(over.chars().count(), 501);
    for prompt in [over.as_str(), "/x one\ntwo", "/x one\r\ntwo"] {
        assert!(
            matches!(typed(prompt), FirstTyped::ThroughFile { .. }),
            "{prompt:?}"
        );
    }
    assert_eq!(head_of("/x one\r\ntwo"), "/x one");
}

#[test]
fn a_tab_after_the_command_still_makes_a_skill_prompt() {
    let prompt = format!("/x\t{}", long("text"));
    assert_eq!(head_of(&prompt), format!("/x\t{}", "text"));
}

#[test]
fn a_plugin_command_goes_through_a_file_and_keeps_its_plugin_in_the_head() {
    assert_eq!(head_of(&long("/foundry:x go")), "/foundry:x go");
    let first = format!("/foundry:x {}", "a".repeat(190));
    assert_eq!(first.chars().count(), 201);
    assert_eq!(head_of(&long(&first)), "/foundry:x");
}

#[test]
fn a_path_a_lone_slash_or_no_slash_is_typed_as_it_is() {
    for start in [
        "/Users/tom/notes.md summarise",
        "/ some text",
        "fix the login",
        "/x: go",
        "/:x go",
        "/x/ go",
    ] {
        assert_eq!(typed(&long(start)), FirstTyped::AsIs, "{start:?}");
    }
}

#[test]
fn a_first_line_of_200_characters_is_the_head_and_one_of_201_leaves_the_command() {
    let first = format!("/x {}", "a".repeat(197));
    assert_eq!(first.chars().count(), 200);
    assert_eq!(head_of(&long(&first)), first);
    let first = format!("/x {}", "é".repeat(197));
    assert_eq!(first.chars().count(), 200);
    assert_eq!(head_of(&long(&first)), first);
    let first = format!("/x {}", "日".repeat(147));
    assert_eq!(head_of(&long(&first)), first);
    let first = format!("/x {}", "é".repeat(198));
    assert_eq!(first.chars().count(), 201);
    assert_eq!(head_of(&long(&first)), "/x");
}

#[test]
fn a_head_that_would_push_the_line_past_500_leaves_the_command() {
    let first = format!("/x {}", "a".repeat(197));
    let path = format!("/{}/p.prompt.md", "d".repeat(250));
    let line = line_with(&long(&first), &path);
    assert_eq!(line, format!("/x{READ_FIRST}{path}"));
    assert!(line.chars().count() <= 500);
}

#[test]
fn a_path_is_measured_in_characters_not_bytes() {
    let first = format!("/x {}", "a".repeat(197));
    let fill = 500 - 200 - READ_FIRST.chars().count() - "//p.prompt.md".len();
    let path = format!("/{}/p.prompt.md", "é".repeat(fill));
    let line = line_with(&long(&first), &path);
    assert_eq!(line, format!("{first}{READ_FIRST}{path}"));
    assert_eq!(line.chars().count(), 500);
    assert!(line.len() > 500);
}

#[test]
fn a_line_that_cannot_fit_or_a_path_with_a_line_break_is_the_command_line_error() {
    let token = format!("/{}", "n".repeat(440));
    let error = first_typed(&long(&token), Path::new(PATH)).unwrap_err();
    assert!(matches!(error, SessionError::PromptLine), "{error:?}");
    assert!(
        error.to_string().contains("command line is unusable"),
        "{error}"
    );
    for path in ["/data\n/x.prompt.md", "/data\r/x.prompt.md"] {
        let error = first_typed(&long("/x go"), Path::new(path)).unwrap_err();
        assert!(matches!(error, SessionError::PromptLine), "{path:?}");
    }
}

#[test]
fn a_first_line_ended_by_a_lone_carriage_return_stops_there() {
    assert_eq!(head_of(&format!("/x go\r{}", long("more"))), "/x go");
}

#[test]
fn a_body_placeholder_in_the_first_line_stays_as_written() {
    assert_eq!(head_of(&long("/x keep {body} here")), "/x keep {body} here");
}

#[test]
fn a_path_with_a_space_is_quoted_and_the_line_is_one_line() {
    let line = line_with(&long("/x go"), "/a b/c.prompt.md");
    assert_eq!(line, format!("/x go{READ_FIRST}'/a b/c.prompt.md'"));
    assert!(!line.contains(['\n', '\r']), "{line:?}");
}

#[test]
fn the_body_is_the_whole_prompt_byte_for_byte() {
    let prompt = format!("/x résumé ✓\n{}\n\tend 日本語 ", long("naïve"));
    match typed(&prompt) {
        FirstTyped::ThroughFile { body, .. } => assert_eq!(body.as_bytes(), prompt.as_bytes()),
        FirstTyped::AsIs => panic!("typed as it is"),
    }
}

#[test]
fn quote_path_quotes_only_a_path_with_whitespace_or_a_quote() {
    assert_eq!(quote_path("/a/b.md"), "/a/b.md");
    assert_eq!(quote_path("/a b/m.md"), "'/a b/m.md'");
    assert_eq!(quote_path("/it's/m.md"), "'/it'\\''s/m.md'");
    assert_eq!(quote_path("/say\"hi\"/m.md"), "'/say\"hi\"/m.md'");
}

fn rules(settings: &Value) -> Vec<String> {
    settings["permissions"]["allow"]
        .as_array()
        .unwrap()
        .iter()
        .map(|rule| rule.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn the_read_rule_is_added_beside_an_entry_already_there() {
    let mut settings =
        json!({"hooks": {}, "permissions": {"allow": ["Bash(ls)"], "deny": ["Edit"]}});
    allow_read(&mut settings, Path::new("/d/s.prompt.md"));
    assert_eq!(rules(&settings), ["Bash(ls)", "Read(//d/s.prompt.md)"]);
    assert_eq!(settings["permissions"]["deny"], json!(["Edit"]));
    assert_eq!(settings["hooks"], json!({}));
}

#[test]
fn the_read_rule_creates_its_keys_names_one_file_and_is_added_once() {
    let mut settings = settings_json(Path::new("/d/s.curl"));
    let path = Path::new("/d [x]/a*b?c\\d/s.prompt.md");
    allow_read(&mut settings, path);
    allow_read(&mut settings, path);
    assert_eq!(
        rules(&settings),
        [r"Read(//d \[x\]/a\*b\?c\\d/s.prompt.md)"]
    );
    assert!(settings["hooks"]["Stop"].is_array());
}
