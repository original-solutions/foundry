use super::*;
use crate::factory::github::fake::FakeMerge;

pub(super) const NEVER_RAN: &str = "Stopped: lint did not run on a foundry-queue/ branch.";

fn line(board: &Board) -> (&str, bool) {
    let line = board.line.as_ref().unwrap();
    (line.line.as_deref().unwrap(), line.try_again)
}

fn limit(queue: &Queue) -> u64 {
    queue.rig.config.limits.checks_minutes
}

pub(super) fn stopped_queue() -> Queue {
    let queue = Queue::with(&[12]);
    queue.pass();
    queue.later(limit(&queue) * MINUTE);
    let board = queue.pass();
    assert_eq!(board.line, None);
    assert_eq!(queue.built(12).unwrap().0, 2);
    queue.later(limit(&queue) * MINUTE);
    let board = queue.pass();
    assert_eq!(line(&board), (NEVER_RAN, true));
    queue
}

#[test]
fn a_queue_that_is_simply_running_has_no_line() {
    let queue = Queue::with(&[12]);
    assert_eq!(queue.passes(2).line, None);
}

#[test]
fn a_red_default_branch_is_named_and_each_is_built_on_it_alone() {
    let queue = Queue::with(&[12, 13]);
    queue.main_is_at(MOVED);
    queue.main_says(MOVED, "failure");
    let board = queue.passes(3);
    assert_eq!(line(&board), ("main is red: lint", false));
    assert_eq!(queue.built(12).unwrap().3, MOVED);
    assert_eq!(queue.built(13).unwrap().3, MOVED);
}

#[test]
fn a_check_that_runs_past_its_minutes_is_waited_for_and_named() {
    let queue = Queue::with(&[12]);
    queue.pass();
    queue.candidate_says(12, "running");
    queue.later(limit(&queue) * MINUTE - 1);
    assert_eq!(queue.pass().line, None);
    queue.later(1);
    let said = format!("Waiting for lint for {} minutes", limit(&queue));
    assert_eq!(line(&queue.pass()), (said.as_str(), false));
    assert_eq!(queue.built(12).unwrap().0, 1);
}

#[test]
fn a_check_that_never_ran_twice_stops_the_queue_until_try_again() {
    let queue = stopped_queue();
    let calls = queue.calls(Op::CreateQueueRef).len();
    assert_eq!(line(&queue.passes(3)), (NEVER_RAN, true));
    assert_eq!(queue.calls(Op::CreateQueueRef).len(), calls);
    let records = queue.rig.ledger.queue_records();
    records.ask_try_again(project_id()).unwrap();
    let board = queue.pass();
    assert_eq!(board.line, None);
    assert_eq!(queue.built(12).unwrap().0, 3);
    queue.candidate_says(12, "success");
    assert_eq!(queue.passes(2).line, None);
}

#[test]
fn a_new_coordinator_keeps_the_stop_and_tries_again_when_asked() {
    let mut queue = stopped_queue();
    queue.restart();
    assert_eq!(line(&queue.passes(2)), (NEVER_RAN, true));
    let records = queue.rig.ledger.queue_records();
    records.ask_try_again(project_id()).unwrap();
    assert_eq!(queue.pass().line, None);
    queue.later(limit(&queue) * MINUTE);
    assert_eq!(queue.pass().line, None);
    assert_eq!(queue.built(12).unwrap().0, 3);
}

#[test]
fn a_moved_tip_starts_a_stopped_queue_again() {
    let queue = stopped_queue();
    queue.main_is_at(MOVED);
    queue.main_says(MOVED, "success");
    let board = queue.passes(2);
    assert_eq!(board.line, None);
    let (k, _, _, on) = queue.built(12).unwrap();
    assert_eq!((k, on.as_str()), (3, MOVED));
}

#[test]
fn a_moved_tip_leaves_no_stop_of_the_old_one_in_the_record() {
    let queue = stopped_queue();
    let kept = || {
        let records = queue.rig.ledger.queue_records();
        let stops = records.stops(project_id(), |_| true).unwrap();
        stops.into_iter().map(|stop| stop.tip).collect::<Vec<_>>()
    };
    assert_eq!(kept(), [TIP]);
    queue.main_is_at(MOVED);
    queue.main_says(MOVED, "success");
    queue.pass();
    assert_eq!(kept(), Vec::<String>::new());
}

#[test]
fn a_check_cancelled_twice_stops_the_queue_at_once() {
    let queue = Queue::with(&[12]);
    queue.pass();
    queue.candidate_says(12, "cancelled");
    assert_eq!(queue.pass().line, None);
    queue.candidate_says(12, "timed_out");
    assert_eq!(line(&queue.pass()), (NEVER_RAN, true));
}

#[test]
fn a_tip_whose_check_never_ran_stops_the_queue() {
    let queue = Queue::with(&[12]);
    queue.main_is_at(MOVED);
    queue.pass();
    queue.candidate_says(12, "failure");
    queue.pass();
    queue.candidate_says(12, "failure");
    assert_eq!(queue.pass().line, None);
    queue.later(limit(&queue) * MINUTE);
    let board = queue.passes(2);
    assert_eq!(line(&board), ("Stopped: lint did not run on main.", true));
}

#[test]
fn a_project_condition_that_fails_stops_the_queue_and_is_named() {
    let queue = Queue::with(&[12]);
    queue.passes(2);
    let built = queue.built(12);
    queue.ready(13);
    let ruleset = |bypass: &str| {
        queue.rig.fake.put_ruleset(
            REPO,
            RULESET,
            RulesetView {
                name: "main".into(),
                current_user_can_bypass: Some(bypass.into()),
            },
        );
    };
    ruleset("always");
    let board = queue.passes(2);
    let (why, try_again) = line(&board);
    assert!(why.contains("main") && why.contains("bypass"), "{why}");
    assert!(!try_again);
    assert_eq!(queue.card(&board, 12).state, RunQueueState::Testing);
    let card = queue.card(&board, 13);
    assert_eq!(card.state, RunQueueState::Out);
    assert_eq!(card.why.as_deref(), Some(why));
    assert_eq!(queue.steps(13), Vec::<String>::new());
    ruleset("never");
    let board = queue.passes(2);
    assert_eq!(board.line, None);
    assert_eq!(queue.built(12), built);
    assert_eq!(queue.card(&board, 13).state, RunQueueState::Testing);
}

#[test]
fn a_landing_github_does_not_answer_is_waited_for_then_held() {
    let queue = Queue::with(&[12, 13]);
    queue.passes(2);
    queue.candidate_says(12, "success");
    queue.candidate_says(13, "failure");
    queue.tests_only(|| {
        queue.pass();
        queue.candidate_says(13, "failure");
        queue.pass();
    });
    let landed = queue.merges_at_its_candidate(12);
    queue.main_says(&landed, "success");
    queue.ends(&run_of(12, 1));
    queue
        .rig
        .fake
        .put_merge(REPO, &landed, &head(13), FakeMerge::NoAnswer);
    let waits = "Waiting for GitHub to merge #13 onto main";
    queue.try_pass().unwrap();
    let board = queue.try_pass().unwrap();
    assert_eq!(line(&board), (waits, false));
    for _ in 0..6 {
        queue.later(2 * MINUTE);
        queue.try_pass().unwrap();
    }
    let board = queue.try_pass().unwrap();
    assert_eq!(board.line, None);
    let card = queue.card(&board, 13);
    assert_eq!(card.state, RunQueueState::Person, "{:?}", queue.steps(13));
    assert_eq!(keys(&card), ["no-landing:2"]);
    assert_eq!(queue.refs(), Vec::<String>::new(), "{:?}", queue.steps(13));
}

#[test]
fn each_pause_stops_building_and_keeps_places_presses_and_candidates() {
    let pauses: [fn(&mut Queue, bool); 4] = [
        |queue, on| queue.rig.settings.fleet.paused = on,
        |queue, on| {
            queue.shared.factory = Some(foundry_proto::factory::FactorySettings {
                paused: on,
                ..Default::default()
            });
        },
        |queue, on| {
            let project = queue.shared.project_factory.get_mut(&project_id());
            project.unwrap().on = !on;
        },
        |queue, on| {
            queue.shared.paused = match on {
                true => [me()].into_iter().collect(),
                false => Default::default(),
            };
        },
    ];
    for (which, pause) in pauses.into_iter().enumerate() {
        let mut queue = Queue::with(&[12, 13]);
        queue.press(13, &["protected:.github/workflows/check.yml"]);
        let running = queue.passes(3);
        let built = (queue.built(12), queue.built(13));
        let record = queue.rig.ledger.queue_records().read(project_id()).unwrap();
        let steps = (queue.steps(12), queue.steps(13));
        let refs = queue.refs();
        pause(&mut queue, true);
        queue.main_is_at(MOVED);
        queue.main_says(MOVED, "success");
        queue.ready(14);
        let calls = queue.rig.fake.calls().len();
        let board = queue.passes(3);
        assert_eq!(line(&board), ("Paused", false), "{which}");
        assert_eq!(board.runs, running.runs, "{which}");
        assert_eq!(queue.rig.fake.calls().len(), calls, "{which}");
        assert_eq!((queue.steps(12), queue.steps(13)), steps, "{which}");
        assert_eq!(queue.steps(14), Vec::<String>::new(), "{which}");
        assert_eq!(queue.refs(), refs, "{which}");
        assert_eq!(
            queue.rig.ledger.queue_records().read(project_id()).unwrap(),
            record,
            "{which}"
        );
        assert!(record.unwrap().presses.len() == 1, "{which}");
        queue.main_is_at(TIP);
        pause(&mut queue, false);
        let board = queue.passes(3);
        assert_eq!(board.line, None, "{which}");
        assert_eq!((queue.built(12), queue.built(13)), built, "{which}");
        assert!(queue.built(14).is_some(), "{which}");
    }
}

#[test]
fn a_new_coordinator_times_a_check_from_its_own_first_look() {
    let mut queue = Queue::with(&[12]);
    queue.pass();
    queue.later(limit(&queue) * MINUTE * 2);
    queue.restart();
    queue.pass();
    assert!(!queue.words(12).contains(&"queue-result".to_owned()));
    assert_eq!(queue.built(12).unwrap().0, 1);
    queue.later(limit(&queue) * MINUTE);
    queue.passes(2);
    assert_eq!(queue.built(12).unwrap().0, 2, "{:?}", queue.steps(12));
}

#[test]
fn a_stop_for_content_nobody_tested_outlives_a_moved_tip_until_try_again() {
    let queue = Queue::with(&[12]);
    queue.pass();
    let records = queue.rig.ledger.queue_records();
    let stop = QueueStop {
        why: QueueStopWhy::OtherContent {
            pull: 12,
            commit: TIP.into(),
        },
        tip: TIP.into(),
        tried_again: false,
    };
    records.stop(project_id(), stop).unwrap();
    queue.main_is_at(MOVED);
    queue.main_says(MOVED, "success");
    let said = "Stopped: #12 landed with content that was not tested.";
    assert_eq!(line(&queue.passes(3)), (said, true));
    records.ask_try_again(project_id()).unwrap();
    assert_eq!(queue.pass().line, None);
}
