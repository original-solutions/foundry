use super::*;

mod histories;

const HOUR_MS: u64 = 60 * MINUTE_MS;
const NOW: u64 = 1_000 * HOUR_MS;

fn checks(lint: CheckState, test: CheckState) -> Vec<Check> {
    vec![
        Check {
            name: "lint".into(),
            state: lint,
        },
        Check {
            name: "test".into(),
            state: test,
        },
    ]
}

fn all(state: CheckState) -> Vec<Check> {
    checks(state, state)
}

fn lint(state: CheckState) -> Vec<Check> {
    checks(state, CheckState::Passed)
}

fn content(commit: &str, tree: &str) -> Content {
    Content {
        commit: commit.into(),
        tree: tree.into(),
    }
}

fn snapshot(pulls: Vec<Pull>) -> Snapshot {
    Snapshot {
        now_ms: NOW,
        checks_minutes: 60,
        required: vec!["lint".into(), "test".into()],
        tip: Tip {
            commit: "tip".into(),
            seen_ms: NOW,
            checks: all(CheckState::Passed),
        },
        pulls,
        ..Snapshot::default()
    }
}

fn waiting(number: u64) -> Pull {
    Pull {
        number,
        issue: 100 + number,
        head: format!("h{number}"),
        ready_ms: NOW - HOUR_MS,
        ..Pull::default()
    }
}

fn candidate(number: u64, on: &str, checks: Vec<Check>) -> Candidate {
    Candidate {
        build: 1,
        head: format!("h{number}"),
        on: on.into(),
        result: Built::Made(content(&format!("c{number}"), &format!("t{number}"))),
        built_ms: NOW,
        checks,
        failed: None,
        misses: 0,
        landing: None,
        sent: None,
    }
}

fn failure(number: u64, checks: &[&str]) -> Option<Failure> {
    (!checks.is_empty()).then(|| Failure {
        tree: format!("t{number}"),
        checks: checks.iter().map(ToString::to_string).collect(),
    })
}

fn testing(number: u64, on: &str, checks: Vec<Check>) -> Pull {
    Pull {
        place: Place::Window { entered: number },
        built: 1,
        candidate: Some(candidate(number, on, checks)),
        ..waiting(number)
    }
}

fn with(mut pull: Pull, change: impl FnOnce(&mut Candidate)) -> Pull {
    change(pull.candidate.as_mut().expect("the pull has a candidate"));
    pull
}

fn out(mut pull: Pull, why: StepOut) -> Pull {
    pull.place = Place::Out(why);
    pull
}

fn parked(number: u64, on: &str) -> Pull {
    out(
        with(testing(number, on, lint(CheckState::Failed)), |c| {
            c.failed = failure(number, &["lint"]);
        }),
        StepOut::Failed {
            checks: vec!["lint".into()],
        },
    )
}

fn landing(tip: &str, answer: Option<Landed>) -> Option<Landing> {
    Some(Landing {
        tip: tip.into(),
        asked_ms: NOW,
        waited_ms: 0,
        answer,
    })
}

fn merged(number: u64) -> Merged {
    Merged {
        pull: number,
        onto: "old".into(),
        parent: "old".into(),
        landed: content("tip", &format!("t{number}")),
        candidate: content(&format!("c{number}"), &format!("t{number}")),
        earlier: Vec::new(),
    }
}

fn after_merge_of(number: u64, pulls: Vec<Pull>) -> Snapshot {
    let mut snapshot = snapshot(pulls);
    snapshot.merged = Some(merged(number));
    snapshot.tip.checks = all(CheckState::Pending);
    snapshot
}

fn red(pulls: Vec<Pull>) -> Snapshot {
    let mut snapshot = snapshot(pulls);
    snapshot.tip.checks = lint(CheckState::Failed);
    snapshot
}

fn build(number: u64, entered: u64, k: u32, on: &str) -> Action {
    rebuild(number, entered, k, on, &[], 0)
}

fn rebuild(number: u64, entered: u64, k: u32, on: &str, failed: &[&str], misses: u32) -> Action {
    Action::Build {
        pull: number,
        entered,
        head: format!("h{number}"),
        build: k,
        on: on.into(),
        failed: failure(number, failed),
        misses,
    }
}

fn merge(number: u64) -> Action {
    Action::Merge {
        pull: number,
        head: format!("h{number}"),
        build: 1,
        tip: "tip".into(),
        tree: format!("t{number}"),
    }
}

fn ask(number: u64) -> Action {
    ask_after(number, 0)
}

fn ask_after(number: u64, waited_ms: u64) -> Action {
    Action::AskLanding {
        pull: number,
        head: format!("h{number}"),
        build: 1,
        tip: "tip".into(),
        waited_ms,
    }
}

fn lint_fault() -> Fault {
    Fault::Checks(vec!["lint".into()])
}

fn send(number: u64, why: Fault) -> Action {
    Action::SendBack {
        pull: number,
        head: format!("h{number}"),
        build: 1,
        why,
    }
}

fn hold(number: u64, why: Hold) -> Action {
    Action::Hold {
        pull: number,
        head: format!("h{number}"),
        why,
    }
}

fn step(number: u64, why: StepOut) -> Action {
    Action::StepOut { pull: number, why }
}

fn failed_out(number: u64) -> Action {
    step(
        number,
        StepOut::Failed {
            checks: vec!["lint".into()],
        },
    )
}

fn actions(snapshot: &Snapshot) -> Vec<Action> {
    decide(snapshot).actions
}

mod shape {
    use super::*;

    #[test]
    fn an_empty_queue_gives_nothing_to_do() {
        assert_eq!(decide(&snapshot(vec![])), Decision::default());
    }

    #[test]
    fn a_project_with_no_required_check_builds_and_merges_nothing() {
        let mut snapshot = snapshot(vec![testing(1, "tip", vec![]), waiting(2)]);
        snapshot.required.clear();
        assert_eq!(actions(&snapshot), vec![]);
    }

    #[test]
    fn the_front_merges_when_every_required_check_passed_on_the_tip() {
        let snapshot = snapshot(vec![testing(1, "tip", all(CheckState::Passed))]);
        assert_eq!(actions(&snapshot), vec![merge(1)]);
    }

    #[test]
    fn a_required_check_the_candidate_does_not_list_is_not_a_pass() {
        let mut snapshot = snapshot(vec![testing(1, "tip", all(CheckState::Passed))]);
        snapshot.required.push("e2e".into());
        assert_eq!(actions(&snapshot), vec![]);
    }

    #[test]
    fn a_check_that_is_not_required_counts_for_nothing() {
        let mut failing = all(CheckState::Passed);
        failing.push(Check {
            name: "nightly".into(),
            state: CheckState::Failed,
        });
        let snapshot = snapshot(vec![testing(1, "tip", failing)]);
        assert_eq!(actions(&snapshot), vec![merge(1)]);
    }

    #[test]
    fn one_that_is_green_behind_the_front_waits_for_the_front() {
        let snapshot = snapshot(vec![
            testing(1, "tip", all(CheckState::Pending)),
            testing(2, "c1", all(CheckState::Passed)),
        ]);
        assert_eq!(actions(&snapshot), vec![]);
    }

    #[test]
    fn one_built_on_the_tip_behind_the_front_waits_for_the_front() {
        let snapshot = snapshot(vec![
            testing(1, "tip", all(CheckState::Pending)),
            testing(2, "tip", all(CheckState::Passed)),
        ]);
        assert_eq!(actions(&snapshot), vec![]);
    }

    #[test]
    fn a_build_that_was_interrupted_is_built_again_under_the_next_number() {
        let interrupted = with(testing(1, "tip", vec![]), |c| {
            c.result = Built::Building;
            c.failed = failure(1, &["lint"]);
        });
        assert_eq!(
            actions(&snapshot(vec![interrupted])),
            vec![rebuild(1, 1, 2, "tip", &["lint"], 0)]
        );
    }

    #[test]
    fn a_candidate_of_an_earlier_head_is_never_merged() {
        let pushed = with(testing(1, "tip", all(CheckState::Passed)), |c| {
            c.head = "before".into();
        });
        assert_eq!(
            actions(&snapshot(vec![pushed])),
            vec![build(1, 1, 2, "tip")]
        );
    }

    #[test]
    fn a_build_github_refused_is_held_with_its_words() {
        let refused = with(testing(1, "tip", vec![]), |c| {
            c.result = Built::Refused("Resource not accessible".into());
        });
        assert_eq!(
            actions(&snapshot(vec![refused])),
            vec![hold(
                1,
                Hold::BuildRefused("Resource not accessible".into())
            )]
        );
    }

    #[test]
    fn a_merge_refused_on_this_tip_is_held_and_one_refused_on_an_older_tip_is_not() {
        let refused = |tip: &str| {
            with(testing(1, "tip", all(CheckState::Passed)), |c| {
                c.sent = Some(Sent::Refused {
                    tip: tip.into(),
                    words: "Review required".into(),
                });
            })
        };
        assert_eq!(
            actions(&snapshot(vec![refused("tip")])),
            vec![hold(1, Hold::MergeRefused("Review required".into()))]
        );
        assert_eq!(actions(&snapshot(vec![refused("old")])), vec![merge(1)]);
    }

    #[test]
    fn a_merge_whose_answer_was_lost_is_held_even_when_the_tip_moved() {
        for on in ["tip", "old"] {
            let lost = with(testing(1, on, all(CheckState::Passed)), |c| {
                c.sent = Some(Sent::Lost);
            });
            assert_eq!(
                actions(&snapshot(vec![lost])),
                vec![hold(1, Hold::AnswerLost)]
            );
        }
    }

    #[test]
    fn one_held_for_a_person_is_never_built() {
        let mut held = waiting(1);
        held.place = Place::Held;
        assert_eq!(actions(&snapshot(vec![held])), vec![]);
    }
}

mod line {
    use super::*;

    #[test]
    fn the_window_is_first_as_it_entered_then_the_others_by_their_order() {
        let mut second = testing(9, "tip", Vec::new());
        second.place = Place::Window { entered: 1 };
        let mut first = testing(12, "tip", Vec::new());
        first.place = Place::Window { entered: 0 };
        let mut blocking = waiting(8);
        blocking.blocks = 2;
        let mut marked = waiting(20);
        marked.marked = Some(0);
        let mut held = waiting(3);
        held.place = Place::Held;
        let stepped = out(waiting(5), StepOut::Beside { pull: 9 });
        let snapshot = snapshot(vec![
            waiting(7),
            second,
            held,
            blocking,
            stepped,
            first,
            marked,
        ]);
        assert_eq!(super::super::line(&snapshot), [12, 9, 20, 8, 5, 7]);
    }

    #[test]
    fn a_paused_project_has_the_same_line() {
        let mut snapshot = snapshot(vec![waiting(7), testing(9, "tip", Vec::new())]);
        snapshot.pauses.factory = true;
        assert_eq!(super::super::line(&snapshot), [9, 7]);
    }
}

mod unanswered {
    use super::*;

    fn builds(out_ms: u64, others: Vec<Pull>) -> Vec<u64> {
        let aside = out(
            testing(5, "tip", Vec::new()),
            StepOut::Unanswered { out_ms },
        );
        let pulls = [vec![aside], others].concat();
        decide(&snapshot(pulls))
            .actions
            .into_iter()
            .filter_map(|action| match action {
                Action::Build { pull, .. } => Some(pull),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn one_github_did_not_answer_for_is_built_again_ten_minutes_after_it_stepped_aside() {
        assert_eq!(builds(NOW - LANDING_MS, Vec::new()), [5]);
        assert_eq!(builds(NOW - LANDING_MS + 1, Vec::new()), [0; 0]);
        assert_eq!(builds(NOW + 1, Vec::new()), [0; 0]);
    }

    fn rebuilt(on: &str, why: StepOut) -> Pull {
        let aside = with(testing(5, on, Vec::new()), |c| {
            c.failed = failure(5, &["lint"]);
            c.misses = 1;
        });
        out(aside, why)
    }

    fn kept(snapshot: &Snapshot) -> (Option<Failure>, u32) {
        match actions(snapshot).as_slice() {
            [Action::Build { failed, misses, .. }] => (failed.clone(), *misses),
            other => panic!("one build was expected, not {other:?}"),
        }
    }

    #[test]
    fn it_keeps_the_failure_it_was_rebuilt_for_while_its_base_stands() {
        let out_ms = NOW - LANDING_MS;
        let silent = |on| rebuilt(on, StepOut::Unanswered { out_ms });
        let beside = rebuilt("tip", StepOut::Beside { pull: 9 });
        let ahead = testing(1, "tip", all(CheckState::Pending));
        let both = (failure(5, &["lint"]), 1);
        assert_eq!(kept(&snapshot(vec![silent("tip")])), both);
        assert_eq!(kept(&snapshot(vec![ahead, silent("c1")])), both);
        assert_eq!(kept(&after_merge_of(1, vec![silent("c1")])), both);
        assert_eq!(kept(&snapshot(vec![silent("an old tip")])), (None, 0));
        assert_eq!(kept(&snapshot(vec![beside])), (None, 0));
    }

    #[test]
    fn one_behind_it_is_built_while_it_waits() {
        assert_eq!(builds(NOW, vec![waiting(7)]), [7]);
    }
}

mod order {
    use super::*;

    fn first(mut pulls: Vec<Pull>, order: Option<Vec<Named>>) -> u64 {
        let ask = |pulls: Vec<Pull>| {
            let mut snapshot = snapshot(pulls);
            snapshot.order = order.clone();
            match actions(&snapshot).as_slice() {
                [Action::Build { pull, .. }] => *pull,
                other => panic!("one build was expected, not {other:?}"),
            }
        };
        let forward = ask(pulls.clone());
        pulls.reverse();
        assert_eq!(forward, ask(pulls), "the order they are listed in decided");
        forward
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
        lower.issue = 3;
        assert_eq!(first(vec![waiting(1), lower], None), 2);
    }
}

mod window {
    use super::*;

    #[test]
    fn each_is_built_on_the_one_ahead_of_it_once_that_one_is_made() {
        let entering = vec![waiting(1), waiting(2), waiting(3)];
        assert_eq!(actions(&snapshot(entering)), vec![build(1, 1, 1, "tip")]);
        let second = vec![
            testing(1, "tip", all(CheckState::Pending)),
            waiting(2),
            waiting(3),
        ];
        assert_eq!(actions(&snapshot(second)), vec![build(2, 2, 1, "c1")]);
        let third = vec![
            testing(1, "tip", all(CheckState::Pending)),
            testing(2, "c1", all(CheckState::Pending)),
            waiting(3),
        ];
        assert_eq!(actions(&snapshot(third)), vec![build(3, 3, 1, "c2")]);
    }

    #[test]
    fn a_fourth_waits_until_one_of_the_three_leaves() {
        let three = vec![
            testing(1, "tip", all(CheckState::Pending)),
            testing(2, "c1", all(CheckState::Pending)),
            testing(3, "c2", all(CheckState::Pending)),
            waiting(4),
        ];
        assert_eq!(actions(&snapshot(three.clone())), vec![]);
        assert_eq!(
            actions(&after_merge_of(1, three[1..].to_vec())),
            vec![build(4, 4, 1, "c3")]
        );
    }

    #[test]
    fn a_mark_and_a_new_order_move_none_that_is_in_the_window() {
        let three = vec![
            testing(1, "tip", all(CheckState::Passed)),
            testing(2, "c1", all(CheckState::Pending)),
            testing(3, "c2", all(CheckState::Pending)),
            waiting(4),
        ];
        let before = snapshot(three);
        assert_eq!(actions(&before), vec![merge(1)]);
        let mut after = before.clone();
        after.pulls[2].marked = Some(1);
        after.pulls[3].marked = Some(2);
        after.order = Some(
            [4, 3, 2, 1]
                .into_iter()
                .map(|pull| Named {
                    pull,
                    head: format!("h{pull}"),
                })
                .collect(),
        );
        assert_eq!(actions(&after), vec![merge(1)]);
    }

    #[test]
    fn the_window_keeps_the_order_they_entered_in() {
        let mut first = testing(9, "tip", all(CheckState::Passed));
        first.place = Place::Window { entered: 1 };
        let second = testing(2, "c9", all(CheckState::Passed));
        assert_eq!(actions(&snapshot(vec![second, first])), vec![merge(9)]);
    }
}

mod stale {
    use super::*;

    #[test]
    fn one_built_on_a_commit_that_is_no_longer_the_tip_is_built_again() {
        for state in [CheckState::Passed, CheckState::Failed, CheckState::Missing] {
            let moved = with(testing(1, "old", all(state)), |c| {
                c.failed = failure(1, &["lint"]);
                c.misses = 1;
            });
            assert_eq!(
                actions(&snapshot(vec![moved])),
                vec![build(1, 1, 2, "tip")],
                "{state:?}"
            );
        }
    }

    #[test]
    fn one_built_on_a_candidate_whose_merge_is_the_tip_stays_good() {
        let next = testing(2, "c1", all(CheckState::Pending));
        assert_eq!(actions(&after_merge_of(1, vec![next])), vec![]);
    }

    #[test]
    fn a_merge_that_did_not_match_keeps_none_behind_it() {
        let next = testing(2, "c1", all(CheckState::Pending));
        let mut gap = after_merge_of(1, vec![next.clone()]);
        gap.merged.as_mut().unwrap().parent = "someone".into();
        assert_eq!(actions(&gap), vec![build(2, 2, 2, "tip")]);
        assert_eq!(
            decide(&gap).notices,
            vec![Notice::LandedUntested { pull: 1 }]
        );
        gap.tip.checks = all(CheckState::Passed);
        assert_eq!(decide(&gap).notices, vec![]);
        let mut moved = after_merge_of(1, vec![next]);
        moved.tip.commit = "later".into();
        assert_eq!(actions(&moved), vec![build(2, 2, 2, "later")]);
    }

    #[test]
    fn a_merge_with_other_content_stops_the_queue_until_a_person_tries_again() {
        let next = testing(2, "c1", all(CheckState::Pending));
        let mut other = after_merge_of(1, vec![next]);
        other.merged.as_mut().unwrap().landed.tree = "surprise".into();
        let why = Stop::OtherContent {
            pull: 1,
            commit: "tip".into(),
        };
        assert_eq!(actions(&other), vec![Action::Stop(why.clone())]);
        other.stops.push(Stopped {
            why: why.clone(),
            tip: "tip".into(),
            tried_again: false,
        });
        assert_eq!(decide(&other).actions, vec![]);
        assert_eq!(decide(&other).notices, vec![Notice::Stopped(why)]);
        let mut moved = other.clone();
        moved.tip.commit = "later".into();
        assert_eq!(actions(&moved), vec![]);
        other.stops[0].tried_again = true;
        assert_eq!(actions(&other), vec![build(2, 2, 2, "tip")]);
    }

    #[test]
    fn one_ahead_that_left_makes_those_built_on_it_stale() {
        let behind = vec![
            testing(2, "c1", all(CheckState::Passed)),
            testing(3, "c2", all(CheckState::Passed)),
        ];
        assert_eq!(actions(&snapshot(behind)), vec![build(2, 2, 2, "tip")]);
    }

    #[test]
    fn one_built_again_with_the_same_tree_keeps_those_behind_it() {
        let again = |tree: &str| {
            let mut front = with(testing(1, "tip", all(CheckState::Pending)), |c| {
                c.build = 2;
                c.result = Built::Made(content("c1-2", tree));
            });
            front.built = 2;
            front.earlier.push(content("c1", "t1"));
            vec![front, testing(2, "c1", all(CheckState::Pending))]
        };
        assert_eq!(actions(&snapshot(again("t1"))), vec![]);
        assert_eq!(
            actions(&snapshot(again("other"))),
            vec![build(2, 2, 2, "c1-2")]
        );
    }

    #[test]
    fn one_behind_a_stand_in_stays_good_when_the_stand_in_merges() {
        let next = testing(2, "c1-1", all(CheckState::Pending));
        let mut stood_in = after_merge_of(1, vec![next]);
        stood_in
            .merged
            .as_mut()
            .unwrap()
            .earlier
            .push(content("c1-1", "t1"));
        assert_eq!(actions(&stood_in), vec![]);
        stood_in.merged.as_mut().unwrap().earlier[0].tree = "other".into();
        assert_eq!(actions(&stood_in), vec![build(2, 2, 2, "tip")]);
    }

    #[test]
    fn those_behind_one_being_built_again_wait_for_its_tree() {
        let pulls = vec![
            testing(1, "old", all(CheckState::Passed)),
            with(testing(2, "c1", lint(CheckState::Failed)), |c| {
                c.failed = failure(2, &["lint"]);
            }),
            testing(3, "c2", lint(CheckState::Missing)),
            waiting(4),
        ];
        assert_eq!(actions(&snapshot(pulls)), vec![build(1, 1, 2, "tip")]);
    }

    #[test]
    fn a_tip_that_turns_red_makes_those_built_on_candidates_stale() {
        let pulls = vec![
            testing(1, "tip", all(CheckState::Pending)),
            testing(2, "c1", all(CheckState::Passed)),
            testing(3, "c2", all(CheckState::Passed)),
        ];
        assert_eq!(
            actions(&red(pulls)),
            vec![build(2, 2, 2, "tip"), build(3, 3, 2, "tip")]
        );
    }
}

mod landing_tree {
    use super::*;

    fn front(answer: Option<Landing>) -> Snapshot {
        after_merge_of(
            1,
            vec![with(testing(2, "c1", all(CheckState::Passed)), |c| {
                c.landing = answer;
            })],
        )
    }

    #[test]
    fn one_built_on_a_candidate_merges_only_after_github_gives_the_same_tree() {
        assert_eq!(actions(&front(None)), vec![ask(2)]);
        assert_eq!(
            actions(&front(landing("tip", Some(Landed::Tree("t2".into()))))),
            vec![merge(2)]
        );
        assert_eq!(
            actions(&front(landing("tip", Some(Landed::Tree("other".into()))))),
            vec![build(2, 2, 2, "tip")]
        );
    }

    #[test]
    fn a_landing_made_on_an_older_tip_is_asked_for_again() {
        assert_eq!(
            actions(&front(landing("old", Some(Landed::Tree("t2".into()))))),
            vec![ask(2)]
        );
    }

    #[test]
    fn one_built_on_the_tip_is_held_for_another_tree_only_when_its_landing_was_made_there() {
        let made_at = |tip: &str| {
            snapshot(vec![with(
                testing(1, "tip", all(CheckState::Passed)),
                |c| {
                    c.landing = landing(tip, Some(Landed::Tree("other".into())));
                },
            )])
        };
        assert_eq!(actions(&made_at("old")), vec![merge(1)]);
        assert_eq!(
            actions(&made_at("tip")),
            vec![hold(
                1,
                Hold::OtherTree {
                    landing: "other".into(),
                    candidate: "t1".into(),
                }
            )]
        );
    }

    #[test]
    fn a_landing_that_conflicts_is_sent_back_and_one_that_adds_nothing_is_held() {
        assert_eq!(
            actions(&front(landing("tip", Some(Landed::Conflict)))),
            vec![send(2, Fault::Conflict)]
        );
        assert_eq!(
            actions(&front(landing("tip", Some(Landed::Nothing)))),
            vec![hold(2, Hold::NothingToMerge)]
        );
    }

    fn unanswered(waited_ms: u64, since_ms: u64) -> Snapshot {
        let mut snapshot = front(landing("tip", None).map(|landing| Landing {
            waited_ms,
            ..landing
        }));
        snapshot.now_ms = NOW + since_ms;
        snapshot
    }

    #[test]
    fn a_landing_with_no_answer_is_asked_for_ten_minutes_and_then_held() {
        let asking = unanswered(9 * MINUTE_MS, MINUTE_MS);
        assert_eq!(actions(&asking), vec![ask_after(2, 10 * MINUTE_MS)]);
        assert_eq!(
            decide(&asking).notices,
            vec![Notice::WaitingForLanding { pull: 2 }]
        );
        assert_eq!(
            actions(&unanswered(10 * MINUTE_MS, 1)),
            vec![hold(2, Hold::NoLanding)]
        );
    }

    #[test]
    fn the_time_the_queue_was_paused_is_no_time_github_was_asked() {
        for (since, counted) in [(1, 1), (2, 2), (3, 2), (300, 2)] {
            let mut resumed = unanswered(7 * MINUTE_MS, since * MINUTE_MS);
            resumed.pauses.project = true;
            assert_eq!(actions(&resumed), vec![]);
            resumed.pauses.project = false;
            assert_eq!(
                actions(&resumed),
                vec![ask_after(2, (7 + counted) * MINUTE_MS)],
                "{since}"
            );
        }
    }

    #[test]
    fn the_next_goes_on_when_the_front_leaves_for_its_landing() {
        let mut snapshot = front(landing("tip", Some(Landed::Conflict)));
        snapshot
            .pulls
            .push(testing(3, "c2", all(CheckState::Passed)));
        assert_eq!(
            actions(&snapshot),
            vec![send(2, Fault::Conflict), build(3, 3, 2, "tip")]
        );
    }
}

mod blame {
    use super::*;

    fn failing(number: u64, on: &str, failed: &[&str]) -> Pull {
        with(testing(number, on, lint(CheckState::Failed)), |c| {
            c.failed = failure(number, failed);
        })
    }

    #[test]
    fn a_first_failure_is_built_once_more_on_the_same_base() {
        assert_eq!(
            actions(&snapshot(vec![failing(1, "tip", &[])])),
            vec![rebuild(1, 1, 2, "tip", &["lint"], 0)]
        );
        let behind = vec![
            testing(1, "tip", all(CheckState::Pending)),
            failing(2, "c1", &[]),
        ];
        assert_eq!(
            actions(&snapshot(behind)),
            vec![rebuild(2, 2, 2, "c1", &["lint"], 0)]
        );
    }

    #[test]
    fn of_two_failures_on_a_green_tip_one_is_built_and_the_other_keeps_its_place() {
        let mut both = snapshot(vec![failing(1, "tip", &[]), failing(2, "tip", &[])]);
        assert_eq!(actions(&both), vec![rebuild(1, 1, 2, "tip", &["lint"], 0)]);
        both.pulls.push(testing(3, "tip", all(CheckState::Pending)));
        both.pulls.push(waiting(4));
        assert_eq!(actions(&both), vec![rebuild(1, 1, 2, "tip", &["lint"], 0)]);
    }

    #[test]
    fn a_first_failure_of_other_content_does_not_count() {
        let other = |pull: Pull| {
            with(pull, |c| {
                c.failed.as_mut().expect("it failed before").tree = "other".into();
            })
        };
        let again = vec![rebuild(1, 1, 2, "tip", &["lint"], 0)];
        assert_eq!(
            actions(&snapshot(vec![other(failing(1, "tip", &["lint"]))])),
            again
        );
        assert_eq!(
            actions(&snapshot(vec![other(parked(1, "tip"))])),
            vec![build(1, 1, 2, "tip")]
        );
        assert_eq!(
            actions(&after_merge_of(2, vec![other(failing(1, "c2", &["lint"]))])),
            again
        );
    }

    #[test]
    fn one_whose_failure_is_gone_after_a_new_run_is_built_again() {
        for state in [CheckState::Passed, CheckState::Pending] {
            let run_again = |on: &str| with(parked(2, on), |c| c.checks = lint(state));
            assert_eq!(
                actions(&snapshot(vec![run_again("tip")])),
                vec![build(2, 1, 2, "tip")],
                "{state:?}"
            );
            assert_eq!(
                actions(&after_merge_of(1, vec![run_again("c1")])),
                vec![build(2, 1, 2, "tip")],
                "{state:?}"
            );
            let ahead = testing(1, "tip", all(CheckState::Pending));
            assert_eq!(
                actions(&snapshot(vec![ahead, run_again("c1")])),
                vec![build(2, 2, 2, "c1")],
                "{state:?}"
            );
        }
    }

    #[test]
    fn a_failure_counts_while_another_check_is_pending_and_before_a_missing_one() {
        for other in [CheckState::Pending, CheckState::Missing] {
            let failed = testing(1, "tip", checks(CheckState::Failed, other));
            assert_eq!(
                actions(&snapshot(vec![failed])),
                vec![rebuild(1, 1, 2, "tip", &["lint"], 0)],
                "{other:?}"
            );
        }
    }

    #[test]
    fn only_a_completed_failure_counts() {
        for state in [CheckState::Pending, CheckState::NoRun] {
            let pull = with(testing(1, "tip", lint(state)), |c| {
                c.failed = failure(1, &["lint"])
            });
            assert_eq!(actions(&snapshot(vec![pull])), vec![], "{state:?}");
        }
    }

    #[test]
    fn a_second_failure_on_the_tip_is_judged_by_what_the_tip_says() {
        for (tip, expected) in [
            (CheckState::Passed, vec![send(1, lint_fault())]),
            (
                CheckState::Failed,
                vec![step(
                    1,
                    StepOut::TipRed {
                        checks: vec!["lint".into()],
                    },
                )],
            ),
            (CheckState::Pending, vec![failed_out(1)]),
            (CheckState::NoRun, vec![failed_out(1)]),
            (CheckState::Cancelled, vec![failed_out(1)]),
        ] {
            let mut snapshot = snapshot(vec![failing(1, "tip", &["lint"])]);
            snapshot.tip.checks = lint(tip);
            assert_eq!(actions(&snapshot), expected, "{tip:?}");
        }
        assert_eq!(
            actions(&snapshot(vec![failing(1, "gone", &["lint"])])),
            vec![build(1, 1, 2, "tip")]
        );
    }

    #[test]
    fn one_that_waits_for_the_tip_is_judged_when_the_tip_answers() {
        for (tip, expected) in [
            (CheckState::Passed, vec![send(1, lint_fault())]),
            (CheckState::Failed, vec![]),
            (CheckState::Pending, vec![]),
        ] {
            let mut snapshot = snapshot(vec![parked(1, "tip")]);
            snapshot.tip.checks = lint(tip);
            assert_eq!(actions(&snapshot), expected, "{tip:?}");
        }
        assert_eq!(
            actions(&snapshot(vec![parked(1, "gone")])),
            vec![build(1, 1, 2, "tip")]
        );
    }

    #[test]
    fn the_words_name_only_the_checks_the_tip_is_known_to_pass() {
        let both = with(testing(1, "tip", all(CheckState::Failed)), |c| {
            c.failed = failure(1, &["lint"]);
        });
        let mut snapshot = snapshot(vec![both]);
        snapshot.tip.checks = checks(CheckState::Passed, CheckState::Pending);
        assert_eq!(actions(&snapshot), vec![send(1, lint_fault())]);
    }

    #[test]
    fn a_first_failure_of_what_turns_out_red_on_the_tip_does_not_count() {
        let failed_test = with(
            testing(1, "tip", checks(CheckState::Passed, CheckState::Failed)),
            |c| c.failed = failure(1, &["lint"]),
        );
        let test_out = StepOut::Failed {
            checks: vec!["test".into()],
        };
        let test_fault = Fault::Checks(vec!["test".into()]);
        for (tip, in_the_window, waiting_for_the_tip) in [
            (
                CheckState::Passed,
                vec![send(1, test_fault.clone())],
                vec![send(1, test_fault)],
            ),
            (CheckState::Pending, vec![step(1, test_out.clone())], vec![]),
            (
                CheckState::Failed,
                vec![rebuild(1, 1, 2, "tip", &["test"], 0)],
                vec![build(1, 1, 2, "tip")],
            ),
        ] {
            let mut snapshot = snapshot(vec![failed_test.clone()]);
            snapshot.tip.checks = lint(tip);
            assert_eq!(actions(&snapshot), in_the_window, "{tip:?}");
            snapshot.pulls = vec![out(failed_test.clone(), test_out.clone())];
            assert_eq!(actions(&snapshot), waiting_for_the_tip, "{tip:?}");
        }
    }

    #[test]
    fn a_second_failure_behind_another_waits_for_that_one_to_merge() {
        let ahead = testing(1, "tip", all(CheckState::Pending));
        assert_eq!(
            actions(&snapshot(vec![ahead.clone(), failing(2, "c1", &["lint"])])),
            vec![failed_out(2)]
        );
        assert_eq!(actions(&snapshot(vec![ahead, parked(2, "c1")])), vec![]);
    }

    #[test]
    fn it_is_sent_back_once_the_one_ahead_merged_and_its_landing_tree_is_the_same() {
        assert_eq!(
            actions(&after_merge_of(1, vec![parked(2, "c1")])),
            vec![ask(2)]
        );
        let answered = |answer| {
            after_merge_of(
                1,
                vec![with(parked(2, "c1"), |c| {
                    c.landing = landing("tip", Some(answer));
                })],
            )
        };
        assert_eq!(
            actions(&answered(Landed::Tree("t2".into()))),
            vec![send(2, lint_fault())]
        );
        assert_eq!(
            actions(&answered(Landed::Tree("other".into()))),
            vec![build(2, 1, 2, "tip")]
        );
        assert_eq!(
            actions(&answered(Landed::Conflict)),
            vec![send(2, Fault::Conflict)]
        );
        assert_eq!(
            actions(&answered(Landed::Nothing)),
            vec![hold(2, Hold::NothingToMerge)]
        );
    }

    #[test]
    fn one_whose_landing_tree_differs_is_built_on_the_tip_alone() {
        let differs = with(parked(2, "c1"), |c| {
            c.landing = landing("tip", Some(Landed::Tree("other".into())));
        });
        let pulls = vec![testing(3, "tip", all(CheckState::Pending)), differs];
        assert_eq!(
            actions(&after_merge_of(1, pulls)),
            vec![build(2, 4, 2, "tip")]
        );
    }

    #[test]
    fn a_tip_the_queue_made_passes_until_its_own_run_fails() {
        let mut own_run = after_merge_of(1, vec![parked(2, "c1")]);
        for state in [CheckState::Pending, CheckState::NoRun, CheckState::Missing] {
            own_run.tip.checks = lint(state);
            assert_eq!(actions(&own_run), vec![ask(2)], "{state:?}");
        }
        own_run.tip.checks = lint(CheckState::Failed);
        assert_eq!(actions(&own_run), vec![]);
    }

    #[test]
    fn it_is_forgotten_when_the_one_ahead_left_or_changed() {
        assert_eq!(
            actions(&snapshot(vec![parked(2, "c1")])),
            vec![build(2, 1, 2, "tip")]
        );
        let mut changed = with(testing(1, "tip", all(CheckState::Pending)), |c| {
            c.result = Built::Made(content("c1-2", "other"));
        });
        changed.earlier.push(content("c1", "t1"));
        assert_eq!(
            actions(&snapshot(vec![changed, parked(2, "c1")])),
            vec![build(2, 2, 2, "c1-2")]
        );
    }

    #[test]
    fn it_is_not_forgotten_while_the_one_ahead_is_being_built_again() {
        let pulls = vec![failing(1, "tip", &[]), parked(2, "c1")];
        assert_eq!(
            actions(&snapshot(pulls)),
            vec![rebuild(1, 1, 2, "tip", &["lint"], 0)]
        );
    }

    #[test]
    fn those_behind_one_that_leaves_are_built_again_in_the_same_answer() {
        let pulls = vec![
            failing(1, "tip", &["lint"]),
            testing(2, "c1", all(CheckState::Passed)),
            testing(3, "c2", all(CheckState::Passed)),
        ];
        assert_eq!(
            actions(&snapshot(pulls)),
            vec![send(1, lint_fault()), build(2, 2, 2, "tip")]
        );
    }
}

mod sending_back {
    use super::*;

    fn conflict(number: u64, on: &str) -> Pull {
        with(testing(number, on, vec![]), |c| c.result = Built::Conflict)
    }

    #[test]
    fn the_third_send_back_is_a_hold_for_a_person() {
        for (sent, held) in [(0, false), (1, false), (2, true), (3, true)] {
            for (mut pull, why) in [
                (
                    with(testing(1, "tip", lint(CheckState::Failed)), |c| {
                        c.failed = failure(1, &["lint"]);
                    }),
                    lint_fault(),
                ),
                (parked(1, "tip"), lint_fault()),
                (conflict(1, "tip"), Fault::Conflict),
            ] {
                pull.sent_back = sent;
                let expected = if held {
                    hold(1, Hold::SentBackTwice(why))
                } else {
                    send(1, why)
                };
                assert_eq!(actions(&snapshot(vec![pull])), vec![expected], "{sent}");
            }
        }
    }

    #[test]
    fn a_conflict_with_a_neighbour_steps_out_until_that_one_merged_or_left() {
        let ahead = testing(1, "tip", all(CheckState::Pending));
        assert_eq!(
            actions(&snapshot(vec![ahead.clone(), conflict(2, "c1")])),
            vec![step(2, StepOut::Beside { pull: 1 })]
        );
        let beside = out(conflict(2, "c1"), StepOut::Beside { pull: 1 });
        assert_eq!(actions(&snapshot(vec![ahead, beside.clone()])), vec![]);
        assert_eq!(
            actions(&after_merge_of(1, vec![beside.clone()])),
            vec![build(2, 1, 2, "tip")]
        );
        assert_eq!(
            actions(&snapshot(vec![parked(1, "gone"), beside])),
            vec![build(1, 1, 2, "tip")]
        );
    }

    #[test]
    fn one_beside_a_neighbour_is_tried_alone_when_the_tip_is_red() {
        let pulls = vec![
            testing(1, "tip", all(CheckState::Pending)),
            out(conflict(2, "c1"), StepOut::Beside { pull: 1 }),
        ];
        assert_eq!(actions(&red(pulls)), vec![build(2, 2, 2, "tip")]);
    }

    #[test]
    fn a_conflict_with_a_candidate_that_has_merged_is_tried_on_the_tip() {
        assert_eq!(
            actions(&after_merge_of(1, vec![conflict(2, "c1")])),
            vec![build(2, 2, 2, "tip")]
        );
    }

    #[test]
    fn one_that_adds_nothing_is_held_on_the_tip_and_steps_out_beside_a_neighbour() {
        let nothing = |number, on| {
            with(testing(number, on, vec![]), |c: &mut Candidate| {
                c.result = Built::Nothing;
            })
        };
        assert_eq!(
            actions(&snapshot(vec![nothing(1, "tip")])),
            vec![hold(1, Hold::NothingToMerge)]
        );
        let ahead = testing(1, "tip", all(CheckState::Pending));
        assert_eq!(
            actions(&snapshot(vec![ahead, nothing(2, "c1")])),
            vec![step(2, StepOut::Beside { pull: 1 })]
        );
    }

    #[test]
    fn a_conflict_on_a_base_that_is_gone_blames_nobody() {
        assert_eq!(
            actions(&snapshot(vec![conflict(1, "old")])),
            vec![build(1, 1, 2, "tip")]
        );
    }
}

mod unfinished {
    use super::*;

    fn stop(check: &str, candidates: &[&str]) -> Stop {
        Stop::Check {
            check: check.into(),
            candidates: candidates.iter().map(ToString::to_string).collect(),
        }
    }

    fn unanswered(number: u64, on: &str, state: CheckState, misses: u32) -> Pull {
        with(testing(number, on, lint(state)), |c| c.misses = misses)
    }

    #[test]
    fn one_missing_or_cancelled_check_builds_again_and_a_second_stops_the_queue() {
        for state in [CheckState::Missing, CheckState::Cancelled] {
            assert_eq!(
                actions(&snapshot(vec![unanswered(1, "tip", state, 0)])),
                vec![rebuild(1, 1, 2, "tip", &[], 1)],
                "{state:?}"
            );
            assert_eq!(
                actions(&snapshot(vec![unanswered(1, "tip", state, 1)])),
                vec![Action::Stop(stop("lint", &["c1"]))],
                "{state:?}"
            );
        }
    }

    #[test]
    fn no_run_at_all_counts_only_after_the_checks_minutes() {
        let mut snapshot = snapshot(vec![unanswered(1, "tip", CheckState::NoRun, 1)]);
        snapshot.now_ms = NOW + 60 * MINUTE_MS - 1;
        assert_eq!(actions(&snapshot), vec![]);
        snapshot.now_ms += 1;
        assert_eq!(
            actions(&snapshot),
            vec![Action::Stop(stop("lint", &["c1"]))]
        );
    }

    #[test]
    fn a_check_that_is_running_is_waited_for_and_named_after_the_checks_minutes() {
        let mut snapshot = snapshot(vec![unanswered(1, "tip", CheckState::Pending, 1)]);
        snapshot.now_ms = NOW + 60 * MINUTE_MS - 1;
        assert_eq!(decide(&snapshot), Decision::default());
        snapshot.now_ms = NOW + 71 * MINUTE_MS;
        assert_eq!(
            decide(&snapshot),
            Decision {
                actions: vec![],
                notices: vec![Notice::WaitingForCheck {
                    pull: 1,
                    check: "lint".into(),
                    minutes: 71
                }],
            }
        );
    }

    #[test]
    fn building_again_for_a_missing_check_keeps_the_failure_before_it() {
        let pull = with(unanswered(1, "tip", CheckState::Missing, 0), |c| {
            c.failed = failure(1, &["lint"]);
        });
        assert_eq!(
            actions(&snapshot(vec![pull])),
            vec![rebuild(1, 1, 2, "tip", &["lint"], 1)]
        );
    }

    #[test]
    fn building_again_for_a_failure_keeps_the_missing_check_before_it() {
        let pull = with(testing(1, "tip", lint(CheckState::Failed)), |c| {
            c.misses = 1;
        });
        assert_eq!(
            actions(&snapshot(vec![pull])),
            vec![rebuild(1, 1, 2, "tip", &["lint"], 1)]
        );
    }

    #[test]
    fn a_stop_sends_nothing_back_and_merges_nothing() {
        let pulls = vec![
            testing(1, "tip", all(CheckState::Passed)),
            unanswered(2, "c1", CheckState::Missing, 1),
            unanswered(3, "c2", CheckState::Cancelled, 1),
            parked(4, "tip"),
        ];
        assert_eq!(
            actions(&snapshot(pulls)),
            vec![Action::Stop(stop("lint", &["c2", "c3"]))]
        );
    }

    #[test]
    fn a_stop_ends_when_a_person_tries_again_or_the_tip_moves() {
        let why = stop("lint", &["c1"]);
        let mut stopped = snapshot(vec![
            unanswered(1, "tip", CheckState::Missing, 1),
            waiting(2),
        ]);
        stopped.stops.push(Stopped {
            why: why.clone(),
            tip: "tip".into(),
            tried_again: false,
        });
        assert_eq!(
            decide(&stopped),
            Decision {
                actions: vec![],
                notices: vec![Notice::Stopped(why)],
            }
        );
        let mut again = stopped.clone();
        again.stops[0].tried_again = true;
        assert_eq!(actions(&again), vec![build(1, 1, 2, "tip")]);
        stopped.tip.commit = "later".into();
        assert_eq!(actions(&stopped), vec![build(1, 1, 2, "later")]);
    }

    #[test]
    fn a_tip_that_gives_no_answer_stops_the_queue_only_when_nothing_else_can_go_on() {
        let mut snapshot = snapshot(vec![parked(1, "tip"), waiting(2)]);
        snapshot.tip.checks = lint(CheckState::Cancelled);
        assert_eq!(actions(&snapshot), vec![build(2, 1, 1, "tip")]);
        snapshot.pulls.pop();
        let why = Stop::TipCheck {
            check: "lint".into(),
            candidates: vec!["c1".into()],
        };
        assert_eq!(actions(&snapshot), vec![Action::Stop(why.clone())]);
        snapshot.stops.push(Stopped {
            why,
            tip: "tip".into(),
            tried_again: true,
        });
        assert_eq!(actions(&snapshot), vec![build(1, 1, 2, "tip")]);
    }
}

mod red_tip {
    use super::*;

    fn tried(number: u64) -> Pull {
        out(
            testing(number, "tip", lint(CheckState::Failed)),
            StepOut::TipRed {
                checks: vec!["lint".into()],
            },
        )
    }

    fn red_out(number: u64) -> Action {
        step(
            number,
            StepOut::TipRed {
                checks: vec!["lint".into()],
            },
        )
    }

    #[test]
    fn each_is_built_on_the_tip_alone_and_the_column_names_the_checks() {
        let snapshot = red(vec![waiting(1), waiting(2), waiting(3), waiting(4)]);
        assert_eq!(
            decide(&snapshot),
            Decision {
                actions: vec![
                    build(1, 1, 1, "tip"),
                    build(2, 2, 1, "tip"),
                    build(3, 3, 1, "tip"),
                ],
                notices: vec![Notice::TipRed {
                    checks: vec!["lint".into()]
                }],
            }
        );
    }

    #[test]
    fn the_fix_merges_when_it_is_fourth_in_line() {
        let mut pulls = vec![
            testing(1, "tip", lint(CheckState::Failed)),
            testing(2, "tip", lint(CheckState::Failed)),
            testing(3, "tip", lint(CheckState::Failed)),
            waiting(4),
        ];
        assert_eq!(
            actions(&red(pulls.clone())),
            vec![red_out(1), red_out(2), red_out(3), build(4, 1, 1, "tip")]
        );
        for (index, number) in [1, 2, 3].into_iter().enumerate() {
            pulls[index] = tried(number);
        }
        pulls[3] = testing(4, "tip", all(CheckState::Passed));
        assert_eq!(actions(&red(pulls)), vec![merge(4)]);
    }

    #[test]
    fn a_green_one_behind_others_merges_first() {
        let pulls = vec![
            testing(1, "tip", all(CheckState::Pending)),
            testing(2, "tip", all(CheckState::Passed)),
            testing(3, "tip", all(CheckState::Passed)),
        ];
        assert_eq!(actions(&red(pulls)), vec![merge(2)]);
    }

    #[test]
    fn one_that_fails_what_is_red_waits_for_its_other_checks_before_it_leaves() {
        let pending = testing(1, "tip", checks(CheckState::Failed, CheckState::Pending));
        assert_eq!(actions(&red(vec![pending])), vec![]);
        let missing = testing(1, "tip", checks(CheckState::Failed, CheckState::Missing));
        assert_eq!(actions(&red(vec![missing])), vec![red_out(1)]);
    }

    #[test]
    fn one_that_fails_something_else_is_built_again_and_then_blamed_for_that_alone() {
        let failing = testing(1, "tip", all(CheckState::Failed));
        assert_eq!(
            actions(&red(vec![failing.clone()])),
            vec![rebuild(1, 1, 2, "tip", &["test"], 0)]
        );
        let again = with(failing, |c| c.failed = failure(1, &["test"]));
        assert_eq!(
            actions(&red(vec![again])),
            vec![send(1, Fault::Checks(vec!["test".into()]))]
        );
    }

    #[test]
    fn those_tried_on_this_tip_wait_for_it_to_move_or_turn_green() {
        let mut snapshot = red(vec![tried(1), tried(2)]);
        assert_eq!(actions(&snapshot), vec![]);
        snapshot.pulls.push(waiting(3));
        assert_eq!(actions(&snapshot), vec![build(3, 1, 1, "tip")]);
        snapshot.pulls.pop();
        let mut green = snapshot.clone();
        green.tip.checks = all(CheckState::Passed);
        assert_eq!(actions(&green), vec![build(1, 1, 2, "tip")]);
        snapshot.tip.commit = "later".into();
        assert_eq!(
            actions(&snapshot),
            vec![build(1, 1, 2, "later"), build(2, 2, 2, "later")]
        );
    }

    #[test]
    fn one_is_tried_again_when_a_check_it_failed_is_no_longer_red() {
        use CheckState::{Failed, Passed};
        let again = vec![build(1, 1, 2, "tip")];
        for (own, tip, expected) in [
            (checks(Failed, Failed), checks(Failed, Failed), vec![]),
            (
                checks(Failed, Failed),
                checks(Passed, Failed),
                again.clone(),
            ),
            (
                checks(Failed, Passed),
                checks(Passed, Failed),
                again.clone(),
            ),
            (checks(Passed, Failed), checks(Passed, Failed), vec![]),
            (checks(Passed, Passed), checks(Failed, Failed), again),
        ] {
            let mut snapshot = snapshot(vec![with(tried(1), |c| c.checks = own.clone())]);
            snapshot.tip.checks = tip.clone();
            assert_eq!(actions(&snapshot), expected, "{own:?} on {tip:?}");
        }
    }

    #[test]
    fn a_tip_with_no_answer_does_not_stop_the_queue_while_it_is_red() {
        let failed_other = with(parked(1, "tip"), |c| {
            c.checks = checks(CheckState::Passed, CheckState::Failed);
            c.failed = failure(1, &["test"]);
        });
        let mut snapshot = red(vec![failed_other]);
        snapshot.tip.checks = checks(CheckState::Failed, CheckState::Cancelled);
        assert_eq!(actions(&snapshot), vec![]);
    }
}

mod pause {
    use super::*;

    #[test]
    fn each_pause_builds_and_merges_nothing_and_its_end_goes_on_from_there() {
        let running = [
            snapshot(vec![testing(1, "tip", all(CheckState::Passed)), waiting(2)]),
            snapshot(vec![waiting(1)]),
            snapshot(vec![parked(1, "tip"), testing(2, "old", vec![])]),
        ];
        for before in running {
            let unpaused = decide(&before);
            assert_ne!(unpaused.actions, vec![]);
            for pauses in [
                Pauses {
                    factory: true,
                    ..Pauses::default()
                },
                Pauses {
                    project: true,
                    ..Pauses::default()
                },
                Pauses {
                    machine: true,
                    ..Pauses::default()
                },
            ] {
                let mut paused = before.clone();
                paused.pauses = pauses;
                assert_eq!(
                    decide(&paused),
                    Decision {
                        actions: vec![],
                        notices: vec![Notice::Paused],
                    }
                );
                paused.pauses = Pauses::default();
                assert_eq!(decide(&paused), unpaused);
            }
        }
    }
}
