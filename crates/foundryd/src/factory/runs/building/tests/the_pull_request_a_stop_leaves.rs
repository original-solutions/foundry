use super::*;
use crate::factory::messages::ResumeFrom;
use crate::factory::runs::resume::{self, ResumeStep};
use crate::factory::runs::start::{self, ClaimOutcome, StartStep, Wait};
use crate::factory::runs::stop::{self, StopOutcome, StopStep};
use crate::factory::worker::{AlwaysHeld, Target};
use crate::workspaces::Checkout;
use foundry_proto::settings::SharedSettings;

const NEEDS_INFO: &str = "1. Which database?\nFACTORY-STOP: needs-info";
const STUCK: &str = "The build is red.\nFACTORY-STOP: stuck";
const READY_AGAIN: &str = "2026-10-04T14:00:00Z";
const EDITED: &str = "2026-10-04T13:00:00Z";

fn left(rig: &Rig, run: &RunId) -> Vec<(u64, String)> {
    rig.events(run)
        .iter()
        .filter(|event| event.event == "pr_left")
        .map(|event| {
            (
                event.data["pr"].as_u64().unwrap(),
                event.data["url"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn lookups(rig: &Rig) -> Vec<Vec<String>> {
    rig.sim
        .calls()
        .into_iter()
        .filter(|call| call.starts_with(&["pr".to_owned(), "list".to_owned()]))
        .collect()
}

fn position(rig: &Rig, run: &RunId, name: &str) -> usize {
    rig.names(run)
        .iter()
        .position(|event| event == name)
        .unwrap_or_else(|| panic!("no {name}"))
}

fn assert_ended_as(rig: &Rig, run: &RunId, message: &str, step: &BuildStep) {
    if message == STUCK {
        assert!(matches!(step, BuildStep::Stuck { .. }), "{step:?}");
        assert_eq!(last_event(rig, run).data["outcome"], "stuck");
        assert_eq!(rig.sim.labels(), ["factory:stuck"]);
    } else {
        assert_eq!(step, &BuildStep::NeedsInfo);
        assert_eq!(last_event(rig, run).data["outcome"], "needs-info");
        assert_eq!(rig.sim.labels(), ["factory:needs-info"]);
    }
}

fn label_moves(rig: &Rig) -> usize {
    rig.sim
        .writes()
        .iter()
        .filter(|call| call.contains("--add-label"))
        .count()
}

fn explanations(rig: &Rig) -> usize {
    rig.sim
        .comments()
        .iter()
        .filter(|comment| {
            comment.contains("The factory needs answers")
                || comment.contains("The factory could not finish this issue")
        })
        .count()
}

#[test]
fn is_recorded_before_the_run_finishes() {
    for message in [NEEDS_INFO, STUCK] {
        let (mut rig, run) = built();
        rig.sim.listed_pull(12, BRANCH, "main", LOGIN, false);
        end_turn(&mut rig, 1, message);
        let step = pass(&rig, &run);
        assert_ended_as(&rig, &run, message, &step);
        assert_eq!(left(&rig, &run), [(12, URL12.to_owned())], "{message}");
        assert!(position(&rig, &run, "pr_left") < position(&rig, &run, "finished"));
        let [lookup] = &lookups(&rig)[..] else {
            panic!("{:?}", lookups(&rig));
        };
        for pair in [["--repo", REPO], ["--state", "open"], ["--head", BRANCH]] {
            assert!(lookup.windows(2).any(|two| two == pair), "{lookup:?}");
        }
    }
}

#[test]
fn is_looked_for_on_the_branch_the_run_resumed() {
    for message in [NEEDS_INFO, STUCK] {
        let rig = &mut Rig::new();
        let run = run_id(2);
        building_with(rig, &run, launch(Some(BRANCH), None, Some("main")));
        start_the_session(rig);
        rig.sim.listed_pull(12, BRANCH, "main", LOGIN, false);
        end_turn(rig, 1, message);
        pass(rig, &run);
        assert_eq!(left(rig, &run), [(12, URL12.to_owned())], "{message}");
    }
}

#[test]
fn is_the_one_onto_the_base_the_run_launched_with() {
    for message in [NEEDS_INFO, STUCK] {
        let rig = &mut Rig::new();
        let run = run_id(1);
        building_with(rig, &run, launch(Some(BRANCH), None, Some("release")));
        start_the_session(rig);
        rig.sim.listed_pull(12, BRANCH, "release", LOGIN, false);
        rig.sim.listed_pull(13, BRANCH, "main", LOGIN, false);
        end_turn(rig, 1, message);
        pass(rig, &run);
        assert_eq!(left(rig, &run), [(12, URL12.to_owned())], "{message}");
    }
}

#[test]
fn that_the_next_attempt_would_not_take_is_not_recorded() {
    for message in [NEEDS_INFO, STUCK] {
        for (case, base, author, cross) in [
            ("a fork's", "main", LOGIN, true),
            ("onto another base", "release", LOGIN, false),
            ("by someone else", "main", "eve", false),
        ] {
            let (mut rig, run) = built();
            rig.sim.listed_pull(12, BRANCH, base, author, cross);
            end_turn(&mut rig, 1, message);
            let step = pass(&rig, &run);
            assert_ended_as(&rig, &run, message, &step);
            assert_eq!(lookups(&rig).len(), 1, "{case}");
            assert_eq!(left(&rig, &run), [], "{case}");
        }
    }
}

#[test]
fn is_not_recorded_when_there_is_none_on_the_branch() {
    for message in [NEEDS_INFO, STUCK] {
        let (mut rig, run) = built();
        rig.sim.listed_pull(12, "fac/9-1", "main", LOGIN, false);
        end_turn(&mut rig, 1, message);
        let step = pass(&rig, &run);
        assert_ended_as(&rig, &run, message, &step);
        assert_eq!(lookups(&rig).len(), 1);
        assert_eq!(left(&rig, &run), [], "{message}");
    }
}

#[test]
fn is_not_looked_for_on_a_branch_name_that_could_be_taken_for_an_option() {
    for message in [NEEDS_INFO, STUCK] {
        let rig = &mut Rig::new();
        let run = run_id(1);
        building_with(rig, &run, launch(Some("-x"), None, Some("main")));
        start_the_session(rig);
        rig.sim.listed_pull(12, "-x", "main", LOGIN, false);
        end_turn(rig, 1, message);
        let step = pass(rig, &run);
        assert_ended_as(rig, &run, message, &step);
        assert!(lookups(rig).is_empty());
        assert_eq!(left(rig, &run), [], "{message}");
    }
}

#[test]
fn is_not_looked_for_by_a_run_that_recorded_one_as_opened() {
    for message in [NEEDS_INFO, STUCK] {
        let (mut rig, run) = built();
        rig.write(
            &run,
            Event::PrOpened {
                pr: 12,
                url: URL12.into(),
            },
        );
        rig.sim.listed_pull(12, BRANCH, "main", LOGIN, false);
        end_turn(&mut rig, 1, message);
        let step = pass(&rig, &run);
        assert_ended_as(&rig, &run, message, &step);
        assert!(lookups(&rig).is_empty(), "{message}");
        assert_eq!(left(&rig, &run), [], "{message}");
    }
}

#[test]
fn is_asked_for_again_on_the_next_pass_when_the_lookup_fails() {
    for message in [NEEDS_INFO, STUCK] {
        let (mut rig, run) = built();
        rig.sim.listed_pull(12, BRANCH, "main", LOGIN, false);
        end_turn(&mut rig, 1, message);
        rig.sim.fail("pr list", 1);
        assert!(matches!(
            advance(&rig.ctx(), &run).unwrap_err(),
            RunError::Tracker(_)
        ));
        assert_eq!(left(&rig, &run), [], "{message}");
        assert!(!rig.finished(&run));
        let step = pass(&rig, &run);
        assert_ended_as(&rig, &run, message, &step);
        assert_eq!(left(&rig, &run), [(12, URL12.to_owned())], "{message}");
        assert_eq!(explanations(&rig), 1, "{message}");
        assert_eq!(label_moves(&rig), 1, "{message}");
    }
}

#[test]
fn is_asked_for_again_when_the_time_limit_passes_after_a_lookup_that_failed() {
    for message in [NEEDS_INFO, STUCK] {
        let (mut rig, run, cell) = timed_built();
        rig.sim.listed_pull(12, BRANCH, "main", LOGIN, false);
        end_turn(&mut rig, 1, message);
        rig.sim.fail("pr list", 1);
        assert!(advance(&rig.ctx(), &run).is_err());
        clock_to(&cell, LIMIT_MS + 1);
        let step = limit(&rig, &run, &cell);
        assert!(
            matches!(step, LimitStep::Skipped { .. }),
            "{message}: {step:?}"
        );
        assert!(!rig.finished(&run));
        let step = pass(&rig, &run);
        assert_ended_as(&rig, &run, message, &step);
        assert_eq!(left(&rig, &run), [(12, URL12.to_owned())], "{message}");
        assert_eq!(explanations(&rig), 1, "{message}");
        assert_eq!(label_moves(&rig), 1, "{message}");
        let words = message.lines().next().unwrap();
        assert!(
            rig.sim.comments().iter().any(|said| said.contains(words)),
            "{message}"
        );
    }
}

#[test]
fn is_recorded_when_the_session_stopped_on_the_wrong_account() {
    let (mut rig, run) = built();
    rig.sim.listed_pull(12, BRANCH, "main", LOGIN, false);
    let message = "the session's gh account is x, not rawphp\nFACTORY-STOP: stuck";
    end_turn(&mut rig, 1, message);
    assert!(matches!(pass(&rig, &run), BuildStep::Stuck { .. }));
    assert_eq!(
        last_event(&rig, &run).cause.unwrap()["reason"],
        "session-wrong-account"
    );
    assert_eq!(left(&rig, &run), [(12, URL12.to_owned())]);
}

#[test]
fn is_not_looked_for_after_a_malformed_result_line_or_the_time_limit() {
    let (mut rig, run, _) = timed_built();
    rig.sim.listed_pull(12, BRANCH, "main", LOGIN, false);
    end_turn(&mut rig, 1, "FACTORY-DONE: the pull request");
    assert!(matches!(pass(&rig, &run), BuildStep::Stuck { .. }));
    assert!(lookups(&rig).is_empty());
    assert_eq!(left(&rig, &run), []);

    let (rig, run, cell) = timed_built();
    rig.sim.listed_pull(12, BRANCH, "main", LOGIN, false);
    clock_to(&cell, LIMIT_MS + 1);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    assert!(lookups(&rig).is_empty());
    assert_eq!(left(&rig, &run), []);
}

#[test]
fn is_not_looked_for_after_a_stop_by_a_person() {
    let (rig, run) = built();
    rig.sim.listed_pull(12, BRANCH, "main", LOGIN, false);
    let ctx = rig.ctx();
    let request = stop::request(ctx.ledger, &AlwaysHeld(1), &run).unwrap();
    assert_eq!(request.outcome, StopOutcome::Recorded);
    assert_eq!(
        stop::advance(&ctx, &run).unwrap(),
        StopStep::Stuck {
            reason: messages::STOPPED_BY_HAND.into()
        }
    );
    drop(ctx);
    assert_eq!(last_event(&rig, &run).data["outcome"], "stuck");
    assert!(lookups(&rig).is_empty());
    assert_eq!(left(&rig, &run), []);
}

#[test]
fn is_not_looked_for_after_a_stop_by_a_person_once_the_questions_were_posted() {
    let (mut rig, run) = built();
    rig.sim.listed_pull(12, BRANCH, "main", LOGIN, false);
    end_turn(&mut rig, 1, NEEDS_INFO);
    rig.sim.fail("--add-label", 1);
    assert!(matches!(
        advance(&rig.ctx(), &run).unwrap_err(),
        RunError::Tracker(_)
    ));
    assert!(
        rig.names(&run).contains(&"questions_posted".to_owned()),
        "{:?}",
        rig.names(&run)
    );
    assert_eq!(rig.sim.labels(), ["factory:building"]);
    let ctx = rig.ctx();
    let request = stop::request(ctx.ledger, &AlwaysHeld(1), &run).unwrap();
    assert_eq!(request.outcome, StopOutcome::Recorded);
    assert_eq!(
        stop::advance(&ctx, &run).unwrap(),
        StopStep::Stuck {
            reason: messages::STOPPED_BY_HAND.into()
        }
    );
    drop(ctx);
    assert_eq!(last_event(&rig, &run).data["outcome"], "stuck");
    assert_eq!(rig.sim.labels(), ["factory:stuck"]);
    assert!(lookups(&rig).is_empty());
    assert_eq!(left(&rig, &run), []);
}

#[test]
fn is_not_looked_for_after_a_resume_that_is_refused() {
    let mut rig = Rig::new();
    let run = run_id(1);
    rig.moved(&run, State::Ready, State::Triage);
    rig.write(&run, launch(Some(BRANCH), None, Some("main")));
    rig.moved(&run, State::Triage, State::Building);
    rig.sim.set_labels(&["factory:building"]);
    rig.sim.listed_pull(12, BRANCH, "main", LOGIN, false);
    rig.view = StoreView::builder().online(rig.machine).build();
    assert_eq!(
        resume::advance(&rig.ctx(), &run).unwrap(),
        ResumeStep::Stuck {
            reason: messages::CANNOT_CONFIRM.into()
        }
    );
    assert_eq!(last_event(&rig, &run).data["outcome"], "stuck");
    assert!(lookups(&rig).is_empty());
    assert_eq!(left(&rig, &run), []);
}

#[test]
fn is_recorded_once_when_the_stop_itself_is_retried() {
    for message in [NEEDS_INFO, STUCK] {
        let (mut rig, run) = built();
        rig.sim.listed_pull(12, BRANCH, "main", LOGIN, false);
        end_turn(&mut rig, 1, message);
        rig.sim.fail("issue comment", 1);
        assert!(advance(&rig.ctx(), &run).is_err());
        say(&rig, message);
        let step = pass(&rig, &run);
        assert_ended_as(&rig, &run, message, &step);
        assert_eq!(left(&rig, &run), [(12, URL12.to_owned())], "{message}");
        assert_eq!(lookups(&rig).len(), 1, "{message}");
    }
}

fn start_pass(rig: &Rig, run: &RunId) -> StartStep {
    start::advance(&rig.ctx(), run, &SharedSettings::default()).unwrap()
}

fn ready_again(rig: &Rig, edits: &[(&str, &str)]) {
    rig.sim.comment_as("tom", "1. Postgres.");
    if !edits.is_empty() {
        rig.sim.set_body("Do the thing, on Postgres.");
    }
    rig.sim.set_labels(&["factory:ready"]);
    rig.sim
        .set_approval(approval_answer(READY_AGAIN, "tom", edits));
}

fn assert_the_second_attempt_continues(message: &str, edits: &[(&str, &str)]) {
    let (mut rig, first) = built();
    rig.sim.listed_pull(12, BRANCH, "main", LOGIN, false);
    end_turn(&mut rig, 1, message);
    let step = pass(&rig, &first);
    assert_ended_as(&rig, &first, message, &step);
    let ctx = rig.ctx();
    let closing = ctx
        .tracker()
        .unwrap()
        .open_pull_requests_closing(ctx.repo(), ISSUE.into())
        .unwrap();
    assert!(closing.is_empty(), "GitHub links it to the issue");
    drop(ctx);

    ready_again(&rig, edits);
    assert_claimed_and_continued(&mut rig);
}

fn assert_claimed_and_continued(rig: &mut Rig) {
    let second = match start::claim(
        &rig.ctx(),
        &SharedSettings::default(),
        ISSUE.into(),
        Target::Machine(rig.machine),
    )
    .unwrap()
    {
        ClaimOutcome::Claimed { run } => run,
        other => panic!("{other:?}"),
    };
    assert_eq!(second, run_id(2));
    let before = rig.worker.calls().len();
    rig.worker.on_create(Ok(workspace()));
    rig.worker.on_start_session(Ok(session()));
    assert_eq!(
        start_pass(rig, &second),
        StartStep::Waiting(Wait::Workspace)
    );
    rig.view = StoreView::builder()
        .online(rig.machine)
        .workspace(workspace_record(rig.machine, workspace(), "fac/8-2"))
        .build();
    assert_eq!(
        start_pass(rig, &second),
        StartStep::Started { session: session() }
    );
    let calls = rig.worker.calls().split_off(before);
    let checkouts: Vec<&Checkout> = calls
        .iter()
        .filter_map(|call| match call {
            Call::Create { request, .. } => Some(&request.checkout),
            _ => None,
        })
        .collect();
    assert_eq!(
        checkouts,
        [&Checkout::Branch {
            name: BRANCH.into()
        }]
    );
    let firsts: Vec<_> = calls
        .iter()
        .filter_map(|call| match call {
            Call::StartSession { first, .. } => Some(first),
            _ => None,
        })
        .collect();
    assert_eq!(
        firsts,
        [&messages::resumed(
            REPO,
            ISSUE.into(),
            LOGIN,
            &ResumeFrom::ExistingPr {
                branch: BRANCH.into(),
                pr_url: URL12.into(),
            },
            None,
            BODY_PATH,
        )]
    );
    assert_eq!(
        rig.ctx().seen(&second).unwrap().last_branch.as_deref(),
        Some(BRANCH)
    );
}

#[test]
fn is_continued_by_the_attempt_an_instructor_readies() {
    for message in [NEEDS_INFO, STUCK] {
        assert_the_second_attempt_continues(message, &[]);
    }
}

#[test]
fn is_continued_when_the_issue_text_was_edited_between_the_attempts() {
    for message in [NEEDS_INFO, STUCK] {
        assert_the_second_attempt_continues(message, &[(EDITED, "tom")]);
    }
}

#[test]
fn is_looked_for_by_the_claim_that_takes_the_place_of_a_run_whose_lookup_failed() {
    for message in [NEEDS_INFO, STUCK] {
        let (mut rig, first) = built();
        rig.sim.listed_pull(12, BRANCH, "main", LOGIN, false);
        end_turn(&mut rig, 1, message);
        rig.sim.fail("pr list", 2);
        assert!(advance(&rig.ctx(), &first).is_err());
        ready_again(&rig, &[]);

        assert!(
            matches!(
                start::claim(
                    &rig.ctx(),
                    &SharedSettings::default(),
                    ISSUE.into(),
                    Target::Machine(rig.machine)
                ),
                Err(RunError::Tracker(_))
            ),
            "{message}"
        );
        assert!(!rig.finished(&first), "{message}");
        assert!(rig.events(&run_id(2)).is_empty(), "{message}");
        assert_eq!(rig.sim.labels(), ["factory:ready"], "{message}");

        assert_claimed_and_continued(&mut rig);
        assert_eq!(left(&rig, &first), [(12, URL12.to_owned())], "{message}");
        assert!(
            rig.names(&first)
                .ends_with(&["pr_left".to_owned(), "finished".to_owned()])
        );
    }
}

#[test]
fn is_looked_for_by_the_claim_when_the_questions_were_posted_but_the_move_was_not_recorded() {
    let (mut rig, first) = built();
    rig.sim.listed_pull(12, BRANCH, "main", LOGIN, false);
    end_turn(&mut rig, 1, NEEDS_INFO);
    rig.sim.lose("--remove-assignee", 1);
    assert!(advance(&rig.ctx(), &first).is_err());
    assert_eq!(rig.sim.labels(), ["factory:needs-info"]);
    assert!(lookups(&rig).is_empty());
    ready_again(&rig, &[]);
    assert_claimed_and_continued(&mut rig);
}

#[test]
fn is_recorded_once_when_the_archive_fails_after_it() {
    let (mut rig, run) = built();
    rig.sim.listed_pull(12, BRANCH, "main", LOGIN, false);
    end_turn(&mut rig, 1, NEEDS_INFO);
    rig.worker
        .on_archive(Err(WorkerError::Failed("the machine said no".into())));
    assert!(matches!(
        advance(&rig.ctx(), &run).unwrap_err(),
        RunError::Worker(_)
    ));
    assert_eq!(left(&rig, &run), [(12, URL12.to_owned())]);
    assert!(!rig.finished(&run));
    let step = pass(&rig, &run);
    assert_ended_as(&rig, &run, NEEDS_INFO, &step);
    assert_eq!(left(&rig, &run), [(12, URL12.to_owned())]);
    assert_eq!(lookups(&rig).len(), 1);
}
