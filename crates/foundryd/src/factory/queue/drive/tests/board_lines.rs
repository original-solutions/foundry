use super::direct::{github_says, landed};
use super::*;
use crate::factory::github::read::Mergeable;

fn line(board: &Board) -> (&str, bool) {
    let line = board.line.as_ref().unwrap();
    (line.line.as_deref().unwrap(), line.try_again)
}

#[test]
fn a_queue_that_is_simply_running_has_no_line() {
    let queue = Queue::with(&[12]);
    github_says(&queue, 12, Mergeable::Unknown);
    assert_eq!(queue.passes(2).line, None);
}

#[test]
fn a_project_condition_that_fails_stops_the_queue_and_is_named() {
    let queue = Queue::with(&[12]);
    github_says(&queue, 12, Mergeable::Unknown);
    queue.passes(2);
    github_says(&queue, 12, Mergeable::Mergeable);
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
    assert_eq!(queue.card(&board, 12).state, RunQueueState::Waiting);
    let card = queue.card(&board, 13);
    assert_eq!(card.state, RunQueueState::Out);
    assert_eq!(card.why.as_deref(), Some(why));
    assert_eq!(queue.steps(13), Vec::<String>::new());
    assert_eq!(landed(&queue), Vec::<u64>::new());
    ruleset("never");
    let board = queue.passes(2);
    assert_eq!(board.line, None);
    assert_eq!(landed(&queue), [12, 13]);
}

#[test]
fn each_pause_stops_merging_and_keeps_places_and_presses() {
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
        github_says(&queue, 12, Mergeable::Unknown);
        github_says(&queue, 13, Mergeable::Unknown);
        let running = queue.passes(3);
        let record = queue.rig.ledger.queue_records().read(project_id()).unwrap();
        let steps = (queue.steps(12), queue.steps(13));
        pause(&mut queue, true);
        queue.main_is_at(MOVED);
        queue.main_says(MOVED, "success");
        queue.ready(14);
        github_says(&queue, 12, Mergeable::Mergeable);
        github_says(&queue, 13, Mergeable::Mergeable);
        let calls = queue.rig.fake.calls().len();
        let board = queue.passes(3);
        assert_eq!(line(&board), ("Paused", false), "{which}");
        assert_eq!(board.runs, running.runs, "{which}");
        assert_eq!(queue.rig.fake.calls().len(), calls, "{which}");
        assert_eq!((queue.steps(12), queue.steps(13)), steps, "{which}");
        assert_eq!(queue.steps(14), Vec::<String>::new(), "{which}");
        assert_eq!(
            queue.rig.ledger.queue_records().read(project_id()).unwrap(),
            record,
            "{which}"
        );
        assert!(record.unwrap().presses.len() == 1, "{which}");
        assert_eq!(landed(&queue), Vec::<u64>::new(), "{which}");
        pause(&mut queue, false);
        let board = queue.passes(3);
        assert_eq!(board.line, None, "{which}");
        assert_eq!(landed(&queue), [12, 13, 14], "{which}");
    }
}
