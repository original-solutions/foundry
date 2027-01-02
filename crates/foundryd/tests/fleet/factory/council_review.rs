use foundry_proto::factory::Provider;
use foundry_proto::settings::CouncilLens;
use serde_json::{Value, json};

use super::build::{builds_and_opens, named};
use super::director_council::{can_run, can_seat, on};
use super::{Harness, INSTRUCTOR, Options, codex, config, isolated};

const ISSUE: u64 = 12;
const PR: u64 = 101;
const BODY: &str =
    "Make the widgets faster.\n\n## Acceptance criteria\n\n- [ ] The widgets are fast.\n";
const RECEIPT: &str = "mkdir -p .factory
cat > .factory/ac-receipt.txt <<'RECEIPT'
criterion: The widgets are fast.
test: feature.txt
implementation: feature.txt
result: pass
RECEIPT
agent '- hook: {event: SessionStart}
- wait_prompt
- stop: {last_assistant_message: \"The receipt is written.\"}
- wait_input'
";

fn session() -> String {
    let said = "I read the diff.\nCOUNCIL-READY: yes\nWIN: high\nRISK: low";
    let said = serde_json::to_string(said).unwrap();
    let agent = |told_by: &str| {
        format!(
            "agent '- hook: {{event: SessionStart}}\n- {told_by}\n\
             - stop: {{last_assistant_message: {said}}}\n- wait_input'"
        )
    };
    let (codex, claude) = (agent("first_prompt"), agent("wait_prompt"));
    format!(
        "if [ -n \"$given\" ]; then\n{codex}\n\
         elif [ -e .factory/council-patch.diff ]; then\n{claude}\n\
         else\n{RECEIPT}fi\n"
    )
}

async fn two_of_three_seats_pass_the_review() {
    let h = Harness::start(Options {
        codex: true,
        config: config(&[], &["test -f feature.txt"], 2)
            .replace("  autonomy: pr\n", "  autonomy: pr\n  review: council\n"),
        ..Options::default()
    })
    .await;
    for machine in 1..h.fleet.daemons.len() {
        can_run(
            &h,
            machine,
            vec![can_seat(Provider::Codex), can_seat(Provider::Grok)],
        );
    }
    h.edit_settings(|settings| {
        settings
            .accounts
            .providers
            .entry(Provider::Codex)
            .or_default()
            .order
            .push(codex::identity());
        settings.council = settings
            .council
            .clone()
            .with(CouncilLens::Correctness, on(Provider::Grok, "grok-4.5"))
            .with(CouncilLens::ShippingRisk, on(Provider::Codex, codex::MODEL));
    })
    .await;
    for _ in 0..3 {
        h.script_at("HEAD", &session());
    }
    h.github.pull(PR, "fac/12-1", ISSUE);
    h.script(ISSUE, &builds_and_opens(PR));
    h.github.issue(ISSUE, "Make the widgets faster", BODY);
    h.github.label(ISSUE, "factory:ready", INSTRUCTOR);
    h.reaches(ISSUE, "factory:pr-open").await;

    let steps: Vec<String> = named(&h, ISSUE, "step_changed")
        .iter()
        .filter_map(|data| data["step"].as_str().map(str::to_owned))
        .collect();
    let started: Vec<&String> = steps
        .iter()
        .filter(|step| step.starts_with("council-seats "))
        .collect();
    assert_eq!(started.len(), 1, "{steps:?}");
    let seats: Value = serde_json::from_str(started[0].splitn(4, ' ').nth(3).unwrap()).unwrap();
    assert_eq!(seats.as_array().unwrap().len(), 2, "{seats}");
    let missing: Vec<&String> = steps
        .iter()
        .filter(|step| step.starts_with("council-missing "))
        .collect();
    assert_eq!(missing.len(), 1, "{steps:?}");
    let missing: Value = serde_json::from_str(missing[0].splitn(4, ' ').nth(3).unwrap()).unwrap();
    assert_eq!(
        missing,
        json!([{"provider": "grok", "reason": "not signed in"}])
    );

    let saved = steps
        .iter()
        .find(|step| step.starts_with("council-saved "))
        .expect("the review is saved");
    assert!(saved.contains("\"clean\":true"), "{saved}");

    let comments = h.github.comments_on(PR);
    assert!(
        comments
            .iter()
            .any(|text| text.contains("2 of 3 seats ran. Grok: not available.")),
        "{comments:?}"
    );
    h.no_unknown_calls();
}

#[test]
fn two_of_three_seats_pass_the_review_while_grok_is_signed_in_nowhere() {
    isolated(
        module_path!(),
        "two_of_three_seats_pass_the_review_while_grok_is_signed_in_nowhere",
        two_of_three_seats_pass_the_review,
    );
}
