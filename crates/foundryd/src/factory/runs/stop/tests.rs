
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::time::Duration;

use foundry_proto::ids::WorkspaceId;

use super::*;
use crate::factory::github::FakePull;
use crate::factory::github::fake::Op;
use crate::factory::ledger::events::{Cause, CauseStep, Event, Outcome};
use crate::factory::lifecycle::State;
use crate::factory::messages::STOPPED_BY_HAND;
use crate::factory::runs::Calls;
use crate::factory::runs::testing::*;
use crate::factory::worker::{Call, Lost, StoreView};

const SESSION: &str = "00000000-0000-0000-0000-0000000005e5";
const WS: &str = "00000000-0000-0000-0000-000000000a11";
const BRANCH: &str = "fac/8-1";

fn ws() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xa11))
}

fn fleet(rig: &Rig) -> StoreView {
    StoreView::builder()
        .online(rig.machine)
        .workspace(workspace_record(rig.machine, ws(), BRANCH))
        .build()
}

fn cut_off(rig: &Rig, span: Duration) -> StoreView {
    StoreView::builder()
        .workspace(workspace_record(rig.machine, ws(), BRANCH))
        .unreachable(rig.machine, span)
        .build()
}

fn built(rig: &mut Rig, run: &RunId) {
    let machine = rig.machine.to_string();
    built_at(rig, run, &machine);
}

fn built_at(rig: &mut Rig, run: &RunId, claimed: &str) {
    rig.step(run, &format!("approved {LABELED_AT}"));
    rig.write(
        run,
        Event::Claimed {
            machine: claimed.into(),
            github_user: LOGIN.into(),
        },
    );
    rig.moved(run, State::Ready, State::Triage);
    rig.step(run, &format!("workspace-created {WS}"));
    rig.step(run, "approval-rechecked");
    rig.write(
        run,
        Event::SessionLaunched {
            thread_id: SESSION.into(),
            worktree: Some(WS.into()),
            branch: Some(BRANCH.into()),
            model_instance: None,
            model: Some("opus".into()),
            model_options: None,
            resumed_from: None,
            base: Some("main".into()),
            title: Some("Make it faster".into()),
        },
    );
    rig.moved(run, State::Triage, State::Building);
    rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
    rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
    rig.view = fleet(rig);
}

fn calls(rig: &Rig) -> Vec<Call> {
    rig.worker.calls()
}

#[derive(Clone, Copy)]
enum PullState {
    Open,
    Merged,
    Closed,
}

fn pull(state: PullState) -> crate::factory::github::PullRequest {
    let mut pull = FakePull::new(12, BRANCH, SHA).pull;
    pull.open = matches!(state, PullState::Open);
    pull.merged = matches!(state, PullState::Merged);
    pull
}

fn stuck_comments(rig: &Rig) -> usize {
    rig.fake
        .comments(REPO, ISSUE)
        .iter()
        .filter(|body| body.contains("could not finish this issue"))
        .count()
}

fn seed(rig: &Rig, run: &RunId, events: &[Event]) {
    for event in events {
        rig.write(run, event.clone());
    }
}

fn claimed() -> Event {
    Event::Claimed {
        machine: "mac-mini".into(),
        github_user: LOGIN.into(),
    }
}

fn moved(from: State, to: State) -> Event {
    Event::StateChanged { from, to }
}

fn building() -> Vec<Event> {
    vec![
        claimed(),
        moved(State::Ready, State::Triage),
        moved(State::Triage, State::Building),
    ]
}

fn finish(rig: &Rig, run: &RunId) {
    rig.ledger
        .finish(
            run,
            Outcome::Stuck,
            None,
            None,
            &Cause::new(CauseStep::Start, "seed"),
            None,
        )
        .unwrap();
}

fn stop_line() -> Event {
    Event::StopRequested {
        by: "operator".into(),
    }
}

fn ask(rig: &Rig, run: &RunId) -> StopRequest {
    request(&rig.ledger, rig.guard.as_ref(), run).unwrap()
}

fn event_count(rig: &Rig, run: &RunId) -> usize {
    rig.events(run).len()
}

mod request_stop {
    use super::*;

    #[test]
    fn records_a_stop_for_a_building_run_once() {
        let rig = Rig::on_fake();
        let run = run_id(1);
        seed(&rig, &run, &building());
        assert_eq!(ask(&rig, &run).outcome, StopOutcome::Recorded);
        let last = rig.events(&run).pop().unwrap();
        assert_eq!(last.event, "stop_requested");
        assert_eq!(last.data, serde_json::json!({"by": "operator"}));
        assert_eq!(
            last.cause,
            Some(serde_json::json!({"step": "operator", "reason": "stop-requested"}))
        );
        let before = event_count(&rig, &run);
        assert_eq!(ask(&rig, &run).outcome, StopOutcome::AlreadyRequested);
        assert_eq!(event_count(&rig, &run), before);
    }

    #[test]
    fn writes_nothing_to_a_run_that_finished() {
        let rig = Rig::on_fake();
        let run = run_id(1);
        seed(&rig, &run, &building());
        finish(&rig, &run);
        let before = event_count(&rig, &run);
        assert_eq!(ask(&rig, &run).outcome, StopOutcome::Finished);
        assert_eq!(event_count(&rig, &run), before);
    }

    #[test]
    fn writes_nothing_to_a_run_in_triage_needs_info_or_pr_open() {
        for state in [State::Triage, State::NeedsInfo, State::PrOpen] {
            let rig = Rig::on_fake();
            let run = run_id(1);
            seed(&rig, &run, &[claimed(), moved(State::Ready, state)]);
            let before = event_count(&rig, &run);
            assert_eq!(ask(&rig, &run).outcome, StopOutcome::NotBuilding, "{state}");
            assert_eq!(event_count(&rig, &run), before, "{state}");
        }
    }

    #[test]
    fn writes_nothing_to_a_run_with_no_state_yet() {
        let rig = Rig::on_fake();
        let run = run_id(1);
        seed(&rig, &run, &[claimed()]);
        assert_eq!(ask(&rig, &run).outcome, StopOutcome::NotBuilding);
        assert_eq!(event_count(&rig, &run), 1);
    }

    #[test]
    fn fails_for_a_run_with_no_ledger() {
        let rig = Rig::on_fake();
        let error = request(&rig.ledger, rig.guard.as_ref(), &run_id(1)).unwrap_err();
        assert!(matches!(error, RunError::Invalid(_)), "{error}");
    }

    #[test]
    fn returns_the_progress_it_read_so_a_refusal_needs_no_second_read() {
        let rig = Rig::on_fake();
        let run = run_id(1);
        let mut events = building();
        events.push(moved(State::Building, State::PrOpen));
        seed(&rig, &run, &events);
        let asked = ask(&rig, &run);
        assert_eq!(asked.outcome, StopOutcome::NotBuilding);
        assert_eq!(asked.seen.state, Some(State::PrOpen));
        assert!(not_building_message("id", &asked.seen).contains("its state is pr-open"));
    }

    #[test]
    fn refuses_a_pr_open_run_with_a_stale_stop_line_as_not_building() {
        let rig = Rig::on_fake();
        let run = run_id(1);
        let mut events = building();
        events.push(stop_line());
        events.push(moved(State::Building, State::PrOpen));
        seed(&rig, &run, &events);
        let asked = ask(&rig, &run);
        assert_eq!(asked.outcome, StopOutcome::NotBuilding);
        assert!(
            matches!(asked.answer("ID"), StopAnswer::Refused { message } if message.contains("its state is pr-open"))
        );
    }

    #[test]
    fn is_not_written_when_the_lease_is_lost() {
        let mut rig = Rig::on_fake();
        let run = run_id(1);
        seed(&rig, &run, &building());
        rig.guard = Box::new(Lost);
        let before = event_count(&rig, &run);
        let error = request(&rig.ledger, rig.guard.as_ref(), &run).unwrap_err();
        assert!(matches!(error, RunError::LeaseLost(_)), "{error}");
        assert_eq!(event_count(&rig, &run), before);
        let refused = Rig::on_fake();
        seed(&refused, &run, &[claimed()]);
        assert_eq!(
            request(&refused.ledger, &Lost, &run).unwrap().outcome,
            StopOutcome::NotBuilding
        );
    }
}

mod not_building_message {
    use super::*;

    fn message_for(events: &[Event]) -> String {
        let rig = Rig::on_fake();
        let run = run_id(1);
        seed(&rig, &run, events);
        not_building_message("ID", &rig.ctx().seen(&run).unwrap())
    }

    fn in_state(state: State) -> Vec<Event> {
        vec![claimed(), moved(State::Ready, state)]
    }

    #[test]
    fn says_a_finished_run_is_finished_with_no_way_out() {
        let rig = Rig::on_fake();
        let run = run_id(1);
        seed(&rig, &run, &building());
        finish(&rig, &run);
        assert_eq!(
            not_building_message("ID", &rig.ctx().seen(&run).unwrap()),
            "run ID is not building: it is finished. Only a building run is stopped this way."
        );
    }

    #[test]
    fn says_how_a_run_in_another_state_ends_instead() {
        let base = "run ID is not building: its state is";
        let tail = "Only a building run is stopped this way.";
        assert_eq!(
            message_for(&in_state(State::PrOpen)),
            format!("{base} pr-open. {tail} It ends when its pull request is merged or closed.")
        );
        assert_eq!(
            message_for(&in_state(State::Triage)),
            format!("{base} triage. {tail} To end it, close its issue.")
        );
        assert_eq!(
            message_for(&in_state(State::NeedsInfo)),
            format!("{base} needs-info. {tail} To end it, close its issue.")
        );
        assert_eq!(
            message_for(&in_state(State::Stuck)),
            format!("{base} stuck. {tail}")
        );
    }

    #[test]
    fn says_a_run_with_no_state_has_none_yet() {
        assert_eq!(
            message_for(&[claimed()]),
            "run ID is not building: it has no state yet. Only a building run is stopped this way. To end it, close its issue."
        );
    }
}

mod stop_run {
    use super::*;

    #[test]
    fn leaves_a_stop_for_a_building_run_once_and_says_so() {
        let rig = Rig::on_fake();
        let run = run_id(1);
        seed(&rig, &run, &building());
        assert_eq!(
            ask(&rig, &run).answer("ID"),
            StopAnswer::Stopped {
                already: false,
                message: "stop requested: ID; the issue goes to factory:stuck on the next pass"
                    .into(),
            }
        );
        assert_eq!(
            ask(&rig, &run).answer("ID"),
            StopAnswer::Stopped {
                already: true,
                message:
                    "stop already requested: ID; the issue goes to factory:stuck on the next pass"
                        .into(),
            }
        );
        assert_eq!(
            requested_message("X"),
            "stop requested: X; the issue goes to factory:stuck on the next pass"
        );
        assert_eq!(
            already_requested_message("X"),
            "stop already requested: X; the issue goes to factory:stuck on the next pass"
        );
    }

    #[test]
    fn refuses_a_run_waiting_on_its_pull_request_and_says_how_it_ends() {
        let rig = Rig::on_fake();
        let run = run_id(1);
        let mut events = building();
        events.push(moved(State::Building, State::PrOpen));
        seed(&rig, &run, &events);
        let before = event_count(&rig, &run);
        assert_eq!(
                ask(&rig, &run).answer("ID"),
                StopAnswer::Refused {
                    message: "run ID is not building: its state is pr-open. Only a building run is stopped this way. It ends when its pull request is merged or closed.".into(),
                }
            );
        assert_eq!(event_count(&rig, &run), before);
    }

    #[test]
    fn refuses_a_finished_run_and_a_run_in_triage_with_the_way_to_end_it() {
        let rig = Rig::on_fake();
        let run = run_id(1);
        seed(&rig, &run, &building());
        finish(&rig, &run);
        assert_eq!(
                ask(&rig, &run).answer("ID"),
                StopAnswer::Refused {
                    message: "run ID is not building: it is finished. Only a building run is stopped this way.".into(),
                }
            );
        let triage = Rig::on_fake();
        seed(
            &triage,
            &run,
            &[claimed(), moved(State::Ready, State::Triage)],
        );
        assert!(matches!(
            ask(&triage, &run).answer("ID"),
            StopAnswer::Refused { message } if message.contains("To end it, close its issue.")
        ));
    }
}

mod advance_a_requested_stop;

mod reconcile_a_run;

mod a_run_of_another_repo {
    use super::*;

    #[test]
    fn is_skipped_before_anything_is_read_or_touched() {
        let mut rig = Rig::on_fake();
        let own = run_id(1);
        built(&mut rig, &own);
        rig.write(&own, stop_line());
        let other = RunId::new("rawphp/other", 8, 1).unwrap();
        let reads = rig.fake.calls().len();
        assert_eq!(
            advance(&rig.ctx(), &other).unwrap(),
            StopStep::Skipped { why: "other-repo" }
        );
        assert_eq!(
            reconcile(&rig.ctx(), &other).unwrap(),
            ReconcileStep::Skipped { why: "other-repo" }
        );
        assert_eq!(rig.fake.calls().len(), reads);
        assert!(calls(&rig).is_empty());
        assert!(rig.events(&other).is_empty());
    }

    #[test]
    fn is_judged_by_its_repo_whatever_the_case_of_the_name() {
        let mut rig = Rig::on_fake();
        let run = RunId::new("RawPHP/SoftFac", 8, 1).unwrap();
        built(&mut rig, &run);
        rig.write(&run, stop_line());
        assert!(matches!(
            advance(&rig.ctx(), &run).unwrap(),
            StopStep::Stuck { .. }
        ));
    }
}

mod typed_reconcile_step {
    use foundry_proto::factory::RunEvent;
    use serde_json::json;

    use super::super::{Recorded, step_text};
    use crate::factory::ledger::steps::end_forms::{ACCEPTED, LENIENT, REJECTED};
    use crate::factory::ledger::testing::run;

    fn event_of(text: &str) -> RunEvent {
        let event = RunEvent {
            run: run(8),
            generation: 1,
            ts: String::new(),
            ms: 0,
            event: "step_changed".into(),
            data: json!({ "step": text }),
            cause: None,
        };
        assert_eq!(step_text(&event).as_deref(), Some(text));
        event
    }

    fn recorded(text: &str) -> Recorded {
        Recorded::read(&[event_of(text)])
    }

    fn by_reconcile(variant: &str) -> bool {
        variant.starts_with("Reconcile")
    }

    fn id_of(text: &str) -> &str {
        let rest = text.split_once(' ').map_or("", |(_, rest)| rest);
        rest.split(' ').next().unwrap_or(rest)
    }

    #[test]
    fn every_accepted_and_lenient_form_is_read() {
        let mut read_rows = 0;
        for (variant, text) in ACCEPTED.iter().chain(LENIENT) {
            if !by_reconcile(variant) {
                continue;
            }
            read_rows += 1;
            let recorded = recorded(text);
            match *variant {
                "ReconcileSessionEnded" => {
                    assert!(recorded.session_ended, "{text:?}");
                    assert!(recorded.archiving.is_empty() && recorded.done.is_empty());
                }
                "ReconcileEndRefused" => {
                    let id = text.strip_prefix("reconcile-end-refused ").unwrap();
                    assert_eq!(recorded.end_refused.keys().collect::<Vec<_>>(), [id]);
                    assert!(!recorded.session_ended && recorded.done.is_empty());
                }
                "ReconcileArchiving" => {
                    let id = text.strip_prefix("reconcile-archiving ").unwrap();
                    assert_eq!(recorded.archiving.iter().collect::<Vec<_>>(), [id]);
                    assert!(!recorded.session_ended && recorded.done.is_empty());
                }
                "ReconcileArchived" => {
                    let id = text.strip_prefix("reconcile-archived ").unwrap();
                    assert_eq!(recorded.done.iter().collect::<Vec<_>>(), [id]);
                    assert!(!recorded.session_ended && recorded.archiving.is_empty());
                }
                "ReconcileLeft" => {
                    assert_eq!(recorded.done.iter().collect::<Vec<_>>(), [id_of(text)]);
                    assert!(!recorded.session_ended && recorded.archiving.is_empty());
                }
                other => unreachable!("{other}"),
            }
        }
        assert!(read_rows > 0);
    }

    #[test]
    fn every_gate_and_build_form_leaves_nothing_recorded() {
        let mut passed_rows = 0;
        for (variant, text) in ACCEPTED.iter().chain(LENIENT) {
            if by_reconcile(variant) {
                continue;
            }
            passed_rows += 1;
            let recorded = recorded(text);
            assert!(
                !recorded.session_ended
                    && recorded.archiving.is_empty()
                    && recorded.done.is_empty()
                    && recorded.end_refused.is_empty(),
                "{variant}: {text:?}"
            );
        }
        assert!(passed_rows > 0);
    }

    #[test]
    fn every_rejected_form_leaves_nothing_recorded() {
        let mut passed_rows = 0;
        for (variant, text) in REJECTED {
            if by_reconcile(variant) {
                passed_rows += 1;
                let recorded = recorded(text);
                assert!(
                    !recorded.session_ended
                        && recorded.archiving.is_empty()
                        && recorded.done.is_empty()
                        && recorded.end_refused.is_empty(),
                    "{text:?}"
                );
            }
        }
        assert!(passed_rows > 0);
    }
}
