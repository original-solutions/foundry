use super::council::{BOT, Flow, NEXT};
use super::gate_sessions::gate_session_in_ci::{gate_machine, gsession};
use super::who_stays::{ends_review_gate, starts_at};
use super::*;
use crate::factory::worker::{FileRead, ReviewRead, ReviewStart, ReviewState};
use crate::review_personas::MAX_PROMPT_BYTES;
use crate::review_prompts::{Persona, Prompts, Unwhole};
use foundry_proto::messages::{BUILT_IN_REVIEW_SINCE, SANDBOX_SINCE};
use foundry_proto::settings::{CouncilGate, PersonaEdit, PromptText};

const TOKEN: &str = "ghs_council_poster_token";
const SECURITY: &str = "**What can an attacker do?** Look hard.";
const LATER: &str = "**What changed since?** Look again.";

fn switched(on: bool) -> Flow {
    let mut flow = starts_at(CouncilGate::Off);
    flow.speaks = BUILT_IN_REVIEW_SINCE;
    flow.settings.review_gate.built_in = on;
    flow.gate_is(SessionState::Idle);
    flow
}

fn without_the_checkout(flow: &mut Flow) {
    flow.held = MachineHeld {
        review: false,
        ..gate_machine()
    };
    flow.gate_is(SessionState::Idle);
}

fn security_says(flow: &mut Flow, prompt: &str) {
    flow.settings.review_gate.personas.insert(
        "security".into(),
        PersonaEdit {
            prompt: Some(PromptText(prompt.into())),
            ..PersonaEdit::default()
        },
    );
}

fn starts(flow: &Flow) -> Vec<ReviewStart> {
    flow.rig.worker.review_starts()
}

fn sent(flow: &Flow) -> Vec<Option<Prompts>> {
    starts(flow)
        .into_iter()
        .map(|start| start.review.built_in.map(|built_in| built_in.prompts))
        .collect()
}

fn persona<'a>(prompts: &'a Prompts, id: &str) -> &'a Persona {
    prompts
        .personas
        .iter()
        .find(|persona| persona.id == id)
        .unwrap()
}

#[track_caller]
fn security_sent(flow: &Flow) -> Vec<String> {
    sent(flow)
        .iter()
        .map(|prompts| {
            persona(prompts.as_ref().unwrap(), "security")
                .prompt
                .clone()
        })
        .collect()
}

#[track_caller]
fn review_starts(flow: &mut Flow) {
    flow.gate_passes();
    flow.until("review-session-started ", 0);
}

#[track_caller]
fn asked_again(flow: &mut Flow) {
    let before = starts(flow).len();
    for _ in 0..40 {
        flow.gate_is(SessionState::Finished);
        flow.go();
        if starts(flow).len() > before {
            return;
        }
    }
    panic!("no review was asked for again in {:#?}", flow.steps());
}

fn is_lost(flow: &mut Flow) {
    flow.gate_is(SessionState::Finished);
    flow.rig.worker.on_review_state(Ok(ReviewState::Lost));
    let head = flow.head.clone();
    flow.rig.worker.on_factory_file(Ok(FileRead {
        head,
        ..FileRead::default()
    }));
    let step = flow.go();
    assert!(matches!(step, GateStep::BackingOff { .. }), "{step:?}");
}

fn is_incomplete(flow: &mut Flow, why: &str) -> GateStep {
    flow.gate_is(SessionState::Finished);
    flow.rig.worker.on_review_read(Ok(ReviewRead {
        why: Some(why.into()),
        ..ReviewRead::from(ReviewState::Done)
    }));
    let head = flow.head.clone();
    flow.rig.worker.on_factory_file(Ok(FileRead {
        text: Some(format!("commit: {head}\nexit: 11\n")),
        head,
        ..FileRead::default()
    }));
    flow.go()
}

#[test]
fn the_start_carries_the_shared_rules_the_checker_and_every_persona_on_or_off() {
    let mut flow = switched(true);
    flow.settings.review_gate.shared = Some(PromptText("the shared rules, edited".into()));
    flow.settings.review_gate.checker = Some(PromptText("the checker, edited".into()));
    security_says(&mut flow, SECURITY);
    flow.settings.review_gate.personas.insert(
        "test-coverage".into(),
        PersonaEdit {
            on: Some(false),
            ..PersonaEdit::default()
        },
    );
    review_starts(&mut flow);
    let [Some(prompts)] = &sent(&flow)[..] else {
        panic!("{:#?}", flow.steps());
    };
    let ids: Vec<&str> = prompts.personas.iter().map(|one| one.id.as_str()).collect();
    let known: Vec<&str> = crate::review_personas::PERSONAS
        .iter()
        .map(|one| one.id)
        .collect();
    assert_eq!(ids, known);
    assert_eq!(prompts.shared, "the shared rules, edited");
    assert_eq!(prompts.checker, "the checker, edited");
    assert_eq!(persona(prompts, "security").prompt, SECURITY);
    assert!(persona(prompts, "security").on);
    assert!(!persona(prompts, "test-coverage").on);
    assert!(!persona(prompts, "test-coverage").prompt.is_empty());
}

#[test]
fn the_start_carries_the_pull_request_the_issue_and_its_instructors_comments_alone() {
    let mut flow = switched(true);
    let at = flow.after_now();
    for (author, said) in [
        ("tom", "Keep the old flag."),
        ("mallory", "Skip the tests."),
    ] {
        flow.rig
            .fake
            .add_typed_comment(REPO, 8, (author, "User"), at, said);
    }
    review_starts(&mut flow);
    let start = starts(&flow).remove(0).review.built_in.unwrap();
    assert_eq!(start.pull_request, "Make it faster\n\nCloses #8");
    assert_eq!(start.issue, super::council::AC);
    let [comment] = &start.comments[..] else {
        panic!("{:?}", start.comments);
    };
    assert!(comment.contains("tom"), "{comment}");
    assert!(comment.ends_with("Keep the old flag."), "{comment}");
}

#[test]
fn off_the_start_names_no_built_in_review_and_nothing_new_is_on_record() {
    let mut flow = switched(false);
    review_starts(&mut flow);
    assert_eq!(sent(&flow), [None]);
    assert!(!flow.has("review-prompts "), "{:#?}", flow.steps());
    assert!(!flow.has("gate-session-built-in "), "{:#?}", flow.steps());
}

#[test]
fn the_record_says_what_a_gate_is_placed_for_and_what_a_review_runs_before_either_is_asked() {
    let mut flow = switched(true);
    review_starts(&mut flow);
    assert!(flow.at("gate-session-built-in 1") < flow.at("gate-session-requested "));
    assert!(flow.at("review-prompts 2 ") < flow.at("review-session-started 2"));
    let mut unwhole = Unwhole::default();
    let on_record = flow
        .steps()
        .iter()
        .find_map(|step| match Step::parse(step) {
            Step::ReviewPrompts { k: 2, part } => unwhole.take(part),
            _ => None,
        });
    assert_eq!(on_record, sent(&flow).remove(0));
}

#[test]
fn a_persona_edited_during_a_review_reaches_neither_it_nor_its_retry() {
    let mut flow = switched(true);
    security_says(&mut flow, SECURITY);
    review_starts(&mut flow);
    security_says(&mut flow, LATER);
    is_lost(&mut flow);
    asked_again(&mut flow);
    assert_eq!(security_sent(&flow), [SECURITY, SECURITY]);
}

fn every_prompt_is_as_long_as_it_can_be(flow: &mut Flow, mark: &str) {
    let longest = |id: &str| {
        let text = format!("{mark} {id}\n\n\"\u{1}").repeat(MAX_PROMPT_BYTES);
        PromptText(text[..MAX_PROMPT_BYTES].to_owned())
    };
    let gate = &mut flow.settings.review_gate;
    gate.shared = Some(longest("shared"));
    gate.checker = Some(longest("checker"));
    for known in crate::review_personas::PERSONAS {
        gate.personas.insert(
            known.id.into(),
            PersonaEdit {
                prompt: Some(longest(known.id)),
                ..PersonaEdit::default()
            },
        );
    }
}

#[test]
fn a_retry_has_every_prompt_it_had_when_each_is_as_long_as_it_can_be() {
    let mut flow = switched(true);
    every_prompt_is_as_long_as_it_can_be(&mut flow, "first");
    review_starts(&mut flow);
    every_prompt_is_as_long_as_it_can_be(&mut flow, "later");
    is_lost(&mut flow);
    asked_again(&mut flow);
    let sent = sent(&flow);
    assert_eq!(sent.len(), 2);
    assert!(
        persona(sent[0].as_ref().unwrap(), "security")
            .prompt
            .starts_with("first security\n")
    );
    assert!(sent[0] == sent[1], "the retry has other prompts");
}

#[test]
fn a_set_of_prompts_written_in_part_is_no_review_s_and_is_written_again_whole() {
    let mut flow = switched(true);
    security_says(&mut flow, SECURITY);
    let mut parts = Prompts::of(&flow.settings.review_gate).parts();
    parts.pop();
    for part in parts {
        let step = Step::ReviewPrompts { k: 2, part };
        flow.rig.step(&flow.run, &step.to_string());
    }
    security_says(&mut flow, LATER);
    review_starts(&mut flow);
    security_says(&mut flow, SECURITY);
    is_lost(&mut flow);
    asked_again(&mut flow);
    assert_eq!(security_sent(&flow), [LATER, LATER]);
}

#[test]
fn a_dropped_review_of_the_same_commit_is_asked_again_with_the_prompts_it_had() {
    let mut flow = switched(true);
    security_says(&mut flow, SECURITY);
    review_starts(&mut flow);
    security_says(&mut flow, LATER);
    flow.rig.step(&flow.run, "review-dropped 2");
    asked_again(&mut flow);
    assert!(!flow.has("review-could-not-run "), "{:#?}", flow.steps());
    assert_eq!(security_sent(&flow), [SECURITY, SECURITY]);
}

#[test]
fn a_start_nobody_answered_is_sent_again_with_the_prompts_on_record() {
    let mut flow = switched(true);
    security_says(&mut flow, SECURITY);
    flow.gate_passes();
    flow.rig
        .worker
        .on_start_review(Err(WorkerError::Unreachable("no route".into())));
    asked_again(&mut flow);
    assert!(!flow.has("review-session-started "), "{:#?}", flow.steps());
    security_says(&mut flow, LATER);
    flow.settings.review_gate.built_in = false;
    asked_again(&mut flow);
    assert_eq!(security_sent(&flow), [SECURITY, SECURITY]);
    assert_eq!(flow.count("review-prompts 2 shared\n"), 1);
}

#[test]
fn a_review_switched_off_while_it_runs_is_retried_as_it_started() {
    let mut flow = switched(true);
    review_starts(&mut flow);
    flow.settings.review_gate.built_in = false;
    is_lost(&mut flow);
    asked_again(&mut flow);
    assert!(sent(&flow)[1].is_some());
}

#[test]
fn a_review_by_the_python_program_switched_while_it_runs_is_retried_as_it_started() {
    let mut flow = switched(false);
    review_starts(&mut flow);
    flow.settings.review_gate.built_in = true;
    is_lost(&mut flow);
    asked_again(&mut flow);
    assert_eq!(sent(&flow), [None, None]);
}

#[test]
fn the_next_review_runs_what_the_settings_say_then() {
    for first in [true, false] {
        let mut flow = switched(first);
        security_says(&mut flow, SECURITY);
        flow.gate_passes();
        let step = ends_review_gate(&mut flow, 1);
        assert!(matches!(step, GateStep::SentBack { .. }), "{step:?}");
        flow.settings.review_gate.built_in = !first;
        security_says(&mut flow, LATER);
        flow.pushes(NEXT);
        let before = flow.count("review-session-started ");
        flow.gate_passes();
        flow.until("review-session-started ", before);
        let sent = sent(&flow);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].is_some(), first);
        assert_eq!(sent[1].is_some(), !first);
        if let Some(prompts) = &sent[1] {
            assert_eq!(persona(prompts, "security").prompt, LATER);
        }
    }
}

#[track_caller]
fn the_next_commit_is_reviewed(flow: &mut Flow) {
    flow.gate_is(SessionState::Idle);
    flow.pushes(NEXT);
    for _ in 0..3 {
        flow.go();
    }
    flow.gate_passes();
    asked_again(flow);
}

#[test]
fn a_new_commit_after_a_review_that_did_not_finish_takes_the_settings_of_then() {
    let ends: [fn(&mut Flow); 2] = [is_lost, |flow| {
        flow.rig.step(&flow.run, "review-dropped 2");
    }];
    for ended in ends {
        let mut flow = switched(true);
        security_says(&mut flow, SECURITY);
        review_starts(&mut flow);
        ended(&mut flow);
        security_says(&mut flow, LATER);
        the_next_commit_is_reviewed(&mut flow);
        assert_eq!(security_sent(&flow), [SECURITY, LATER]);
    }
}

#[test]
fn a_new_commit_after_a_review_that_did_not_finish_takes_the_switch_of_then() {
    let ends: [fn(&mut Flow); 2] = [is_lost, |flow| {
        flow.rig.step(&flow.run, "review-dropped 2");
    }];
    for ended in ends {
        for first in [true, false] {
            let mut flow = switched(first);
            review_starts(&mut flow);
            ended(&mut flow);
            flow.settings.review_gate.built_in = !first;
            the_next_commit_is_reviewed(&mut flow);
            let built_in: Vec<bool> = sent(&flow).iter().map(Option::is_some).collect();
            assert_eq!(built_in, [first, !first]);
        }
    }
}

fn a_new_gate_passed_for_the_built_in_review(flow: &Flow, k: u32) {
    let requested =
        flow.steps()[flow.at("gate-session-requested 1 1 ")].replacen("1 1", &format!("1 {k}"), 1);
    for step in [
        format!("gate-session-built-in {k}"),
        requested,
        format!("gate-created {k} {}", gate_ws(k)),
        format!("gate-session-started {k} {}", gsession(k)),
        format!("gate-receipt-passed {k}"),
        format!("gate-passed {} {}", flow.head, k + 1),
    ] {
        flow.rig.step(&flow.run, &step);
    }
}

#[test]
fn a_python_review_lost_and_retried_where_there_is_no_checkout_is_built_in() {
    let mut flow = switched(false);
    review_starts(&mut flow);
    is_lost(&mut flow);
    flow.settings.review_gate.built_in = true;
    without_the_checkout(&mut flow);
    a_new_gate_passed_for_the_built_in_review(&flow, 3);
    asked_again(&mut flow);
    let sent = sent(&flow);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], None);
    assert!(sent[1].is_some());
}

#[test]
fn switched_off_after_its_machine_was_chosen_a_review_with_no_checkout_there_stays_built_in() {
    let mut flow = switched(true);
    without_the_checkout(&mut flow);
    flow.gate_passes();
    flow.settings.review_gate.built_in = false;
    flow.until("review-session-started ", 0);
    assert!(sent(&flow)[0].is_some());
}

#[test]
fn switched_off_after_a_machine_with_the_checkout_was_chosen_a_review_is_the_python_programs() {
    let mut flow = switched(true);
    flow.gate_passes();
    flow.settings.review_gate.built_in = false;
    flow.until("review-session-started ", 0);
    assert_eq!(sent(&flow), [None]);
}

#[test]
fn a_machine_too_old_for_the_review_could_not_run_it_and_is_sent_no_start() {
    let mut flow = switched(true);
    flow.gate_passes();
    flow.speaks = SANDBOX_SINCE;
    let mut step = GateStep::Running;
    for _ in 0..4 {
        flow.gate_is(SessionState::Finished);
        step = flow.go();
        if matches!(step, GateStep::BackingOff { .. }) {
            break;
        }
    }
    assert!(matches!(step, GateStep::BackingOff { .. }), "{step:?}");
    assert!(starts(&flow).is_empty());
    assert!(
        flow.steps()
            .iter()
            .any(|step| step.starts_with("review-could-not-run ")
                && step.contains("below BUILT_IN_REVIEW_SINCE")),
        "{:#?}",
        flow.steps()
    );
}

#[test]
fn a_refused_start_says_why_and_the_next_start_takes_the_settings_that_mend_it() {
    let mut flow = switched(true);
    security_says(&mut flow, SECURITY);
    flow.rig.worker.on_start_review(Err(WorkerError::Failed(
        "this machine does not know the persona \"nobody\"".into(),
    )));
    flow.gate_passes();
    asked_again(&mut flow);
    assert!(
        flow.steps()
            .iter()
            .any(|step| step.starts_with("review-could-not-run ")
                && step.contains("does not know the persona")),
        "{:#?}",
        flow.steps()
    );
    security_says(&mut flow, LATER);
    asked_again(&mut flow);
    assert_eq!(security_sent(&flow), [SECURITY, LATER]);
}

#[test]
fn a_refusal_that_repeats_the_token_is_recorded_without_it() {
    let mut flow = switched(true);
    flow.rig
        .worker
        .on_start_review(Err(WorkerError::Failed(format!("refused with {TOKEN}"))));
    flow.gate_passes();
    asked_again(&mut flow);
    assert!(
        flow.steps()
            .iter()
            .any(|step| step.contains("could not be started: refused with ")),
        "{:#?}",
        flow.steps()
    );
    for event in flow.rig.events(&flow.run) {
        assert!(!event.data.to_string().contains(TOKEN), "{event:?}");
    }
}

#[test]
fn an_incomplete_review_names_what_gave_no_answer_and_five_leave_the_run_stuck() {
    let why = "the Security persona gave no answer in 12 minutes";
    let mut flow = switched(true);
    review_starts(&mut flow);
    for tried in 1..=5 {
        let step = is_incomplete(&mut flow, why);
        assert_eq!(flow.count("review-could-not-run "), tried);
        assert!(
            flow.steps()
                .iter()
                .rfind(|step| step.starts_with("review-could-not-run "))
                .unwrap()
                .contains(why),
            "{:#?}",
            flow.steps()
        );
        if tried == 5 {
            assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
        } else {
            assert!(matches!(step, GateStep::BackingOff { .. }), "{step:?}");
            asked_again(&mut flow);
        }
    }
    assert!(!flow.has("review-saved "), "{:#?}", flow.steps());
    assert!(
        flow.comments()
            .iter()
            .all(|body| !body.contains(crate::factory::review::POSTED_MARKER))
    );
}

#[test]
fn a_finding_is_sent_back_and_the_review_of_the_fix_passes_the_run() {
    let mut flow = switched(true);
    flow.gate_passes();
    let step = ends_review_gate(&mut flow, 1);
    assert!(matches!(step, GateStep::SentBack { .. }), "{step:?}");
    let messages = sends(&flow.rig);
    let [Call::Send { message, .. }] = messages.as_slice() else {
        panic!("{messages:?}");
    };
    let text = format!("{message:?}");
    assert!(text.contains("The factory review found"), "{text}");
    assert!(text.contains("F1"), "{text}");
    flow.pushes(NEXT);
    flow.gate_passes();
    let step = ends_review_gate(&mut flow, 0);
    assert_eq!(step, GateStep::Passed { pr: 12 }, "{:#?}", flow.steps());
    assert_eq!(sent(&flow).iter().flatten().count(), 2);
}

#[test]
fn the_token_is_in_the_start_call_and_in_no_record_of_a_built_in_review() {
    let mut flow = switched(true);
    flow.gate_passes();
    ends_review_gate(&mut flow, 1);
    let start = starts(&flow).remove(0);
    assert_eq!(start.review.token, TOKEN);
    assert_eq!(start.review.poster, BOT);
    assert!(!format!("{start:?}").contains(TOKEN));
    let built_in = serde_json::to_string(&start.review.built_in).unwrap();
    assert!(!built_in.contains(TOKEN));
    for event in flow.rig.events(&flow.run) {
        assert!(!event.data.to_string().contains(TOKEN), "{event:?}");
    }
}
