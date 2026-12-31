use super::*;

const HOUR_MS: u64 = 60 * MINUTE_MS;
const NOW: u64 = 1_000 * HOUR_MS;

fn snapshot(pulls: Vec<Pull>) -> Snapshot {
    Snapshot {
        now_ms: NOW,
        pulls,
        order: None,
    }
}

fn waiting(number: u64) -> Pull {
    Pull {
        number,
        issue: (100 + number).into(),
        head: format!("h{number}"),
        ready_ms: NOW - HOUR_MS,
        ..Pull::default()
    }
}

mod order {
    use super::*;

    fn first(mut pulls: Vec<Pull>, order: Option<Vec<Named>>) -> u64 {
        let ask = |pulls: Vec<Pull>| {
            line(&Snapshot {
                order: order.clone(),
                ..snapshot(pulls)
            })
        };
        let forward = ask(pulls.clone());
        pulls.reverse();
        assert_eq!(forward, ask(pulls), "the order they are listed in decided");
        forward[0]
    }

    fn named(pull: u64) -> Named {
        Named {
            pull,
            head: format!("h{pull}"),
        }
    }

    fn marked(number: u64, mark: u64) -> Pull {
        Pull {
            marked: Some(mark),
            ..waiting(number)
        }
    }

    fn waited(number: u64, ms: u64) -> Pull {
        Pull {
            ready_ms: NOW - ms,
            ..waiting(number)
        }
    }

    #[test]
    fn the_earliest_mark_goes_first() {
        assert_eq!(first(vec![marked(1, 9), marked(2, 4)], None), 2);
    }

    #[test]
    fn a_mark_goes_before_one_that_waited_over_four_hours() {
        assert_eq!(first(vec![waited(1, 9 * HOUR_MS), marked(2, 4)], None), 2);
    }

    #[test]
    fn of_those_over_four_hours_the_longest_wait_goes_first() {
        let mut blocking = waited(1, 5 * HOUR_MS);
        blocking.blocks = 9;
        assert_eq!(
            first(vec![blocking, waited(2, 6 * HOUR_MS)], Some(vec![named(1)])),
            2
        );
    }

    #[test]
    fn over_four_hours_goes_before_the_release_managers_order() {
        let order = Some(vec![named(1), named(2)]);
        assert_eq!(
            first(vec![waiting(1), waited(2, 4 * HOUR_MS + 1)], order.clone()),
            2
        );
        assert_eq!(first(vec![waiting(1), waited(2, 4 * HOUR_MS)], order), 1);
    }

    #[test]
    fn the_release_managers_order_goes_before_the_issues_blocked() {
        let mut blocking = waiting(1);
        blocking.blocks = 5;
        assert_eq!(
            first(vec![blocking, waiting(2)], Some(vec![named(2), named(1)])),
            2
        );
    }

    #[test]
    fn one_that_joined_after_the_order_goes_behind_those_it_names() {
        let mut joined = waiting(1);
        joined.blocks = 5;
        assert_eq!(first(vec![joined, waiting(2)], Some(vec![named(2)])), 2);
    }

    #[test]
    fn one_whose_head_changed_after_the_order_goes_behind_those_it_names() {
        let mut pushed = waiting(1);
        pushed.head = "newer".into();
        assert_eq!(
            first(vec![pushed, waiting(2)], Some(vec![named(1), named(2)])),
            2
        );
    }

    #[test]
    fn those_the_order_does_not_name_keep_the_rule_order() {
        let mut blocking = waiting(2);
        blocking.blocks = 1;
        assert_eq!(first(vec![waiting(1), blocking], Some(vec![named(7)])), 2);
    }

    #[test]
    fn the_most_issues_blocked_goes_before_the_longest_wait() {
        let mut blocking = waited(2, HOUR_MS);
        blocking.blocks = 2;
        let mut longer = waited(1, 3 * HOUR_MS);
        longer.blocks = 1;
        assert_eq!(first(vec![longer, blocking], None), 2);
    }

    #[test]
    fn the_longest_wait_goes_before_the_lower_issue() {
        assert_eq!(
            first(vec![waited(1, HOUR_MS), waited(2, 2 * HOUR_MS)], None),
            2
        );
    }

    #[test]
    fn the_lower_issue_goes_last_of_all_and_not_the_lower_pull_request() {
        let mut lower = waiting(2);
        lower.issue = 3.into();
        assert_eq!(first(vec![waiting(1), lower], None), 2);
    }

    #[test]
    fn every_pull_request_has_a_place_in_the_line() {
        let pulls = vec![waiting(3), waited(1, 6 * HOUR_MS), waiting(2), marked(4, 1)];
        assert_eq!(line(&snapshot(pulls)), [4, 1, 2, 3]);
        assert!(line(&snapshot(Vec::new())).is_empty());
    }
}
