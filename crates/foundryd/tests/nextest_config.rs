const NEXTEST: &str = include_str!("../../../.config/nextest.toml");

#[test]
fn a_failed_tests_output_is_printed_again_after_the_summary() {
    let config: toml::Table = NEXTEST.parse().unwrap();
    let failure_output = config["profile"]["default"]
        .get("failure-output")
        .and_then(toml::Value::as_str);
    assert_eq!(
        failure_output,
        Some("immediate-final"),
        "the gate sends a build session the end of the output, so a failure's message must be there"
    );
}
