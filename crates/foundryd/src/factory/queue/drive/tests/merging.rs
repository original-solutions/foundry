use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::AtomicBool;

use foundry_proto::factory::{FactorySettings, MergeQueue};
use foundry_proto::settings::Limits;

use super::direct::{github_says, joins_and_waits, landed, that_wait};
use super::*;
use crate::factory::council;
use crate::factory::github::fake::{FakeGitHub, Stopped};
use crate::factory::github::read::Mergeable;
use crate::factory::github::{Actor, LatestReview, ReviewState, SquashMerge};
use crate::factory::ledger::events::{Cause, CauseStep};
use crate::factory::queue::entry::{NOT_AT_PR_OPEN, ROUND_WAITING};
use crate::factory::queue_records::OUT_LABEL;
use crate::factory::runs::{self, testing::HeldFor};

const CONFIG_PATH: &str = ".dw/config.yml";
const NOT_SAID: &str = "GitHub did not say whether it merged.";

fn all_mergeable(queue: Queue, prs: &[u64]) -> Queue {
    for pr in prs {
        joins_and_waits(&queue, *pr);
        github_says(&queue, *pr, Mergeable::Mergeable);
    }
    queue
}

fn alone() -> Queue {
    Queue::with(&[12])
}

fn first() -> Queue {
    all_mergeable(that_wait(&[12]), &[12])
}

fn both() -> Queue {
    let queue = that_wait(&[12, 13]);
    queue.passes(1);
    all_mergeable(queue, &[12, 13])
}

fn second() -> Queue {
    let queue = that_wait(&[12, 13]);
    queue.passes(1);
    let queue = all_mergeable(queue, &[12]);
    queue.pass();
    assert_eq!(landed(&queue), [12], "{:?}", queue.steps(12));
    all_mergeable(queue, &[13])
}

fn sent(queue: &Queue, pr: u64) -> Vec<String> {
    let mut calls = queue.calls(Op::SquashMerge);
    calls.retain(|line| line.starts_with(&format!("{pr} ")));
    calls
}

fn reads_before_the_send(opens: fn() -> Queue, pr: u64) -> Vec<Op> {
    let queue = opens();
    let begun = queue.rig.fake.calls().len();
    queue.pass();
    let calls: Vec<Op> = queue
        .rig
        .fake
        .calls()
        .into_iter()
        .skip(begun)
        .map(|(op, _)| op)
        .collect();
    let send = calls.iter().position(|op| *op == Op::SquashMerge);
    assert_eq!(sent(&queue, pr).len(), 1);
    calls[..send.unwrap()].to_vec()
}

fn before_call(
    fake: &FakeGitHub,
    op: Op,
    nth: usize,
    change: impl FnOnce(&FakeGitHub) + Send + 'static,
) {
    if nth <= 1 {
        fake.before(op, change);
    } else {
        fake.before(op, move |fake| before_call(fake, op, nth - 1, change));
    }
}

fn changed_before_its_last_read(
    opens: fn() -> Queue,
    pr: u64,
    op: Op,
    change: impl FnOnce(&FakeGitHub) + Send + 'static,
) -> Queue {
    changed_with_the_queue(opens, pr, op, move |_| change)
}

fn changed_with_the_queue<C: FnOnce(&FakeGitHub) + Send + 'static>(
    opens: fn() -> Queue,
    pr: u64,
    op: Op,
    change_of: impl FnOnce(&Queue) -> C,
) -> Queue {
    let reads = reads_before_the_send(opens, pr);
    let nth = reads.iter().filter(|read| **read == op).count();
    assert!(nth > 0, "{op:?} is not read before the send: {reads:?}");
    let queue = opens();
    let change = change_of(&queue);
    let changed = Arc::new(AtomicBool::new(false));
    let told = changed.clone();
    before_call(&queue.rig.fake, op, nth, move |fake| {
        change(fake);
        told.store(true, Ordering::SeqCst);
    });
    drop(queue.try_pass());
    assert!(changed.load(Ordering::SeqCst), "{op:?}");
    queue
}

fn moves_main(fake: &FakeGitHub) {
    fake.put_file(REPO, CONFIG_PATH, MOVED, CONFIG);
    fake.set_tip(REPO, "main", MOVED);
}

type Change = fn(&FakeGitHub, u64);

fn main_requires(fake: &FakeGitHub, contexts: &[&str], strict: bool) {
    let rule = ChecksRule {
        ruleset: RULESET,
        contexts: contexts.iter().map(|name| (*name).to_owned()).collect(),
        strict,
    };
    let rules = BranchRules {
        rulesets: vec![RULESET],
        checks: vec![rule],
    };
    fake.put_branch_rules(REPO, "main", rules);
}

fn config_adds(fake: &FakeGitHub, from: &str, to: &str) {
    let config = CONFIG.replace(from, to);
    assert_ne!(config, CONFIG);
    for tip in [TIP, &fake.branch_tip(REPO, "main").unwrap()] {
        fake.put_file(REPO, CONFIG_PATH, tip, &config);
    }
}

fn pull_becomes(fake: &FakeGitHub, pr: u64, change: fn(&mut FakePull)) {
    let mut pull = FakePull::new(pr, &format!("fac/{}-1", issue_of(pr)), &head(pr));
    pull.pull.is_draft = false;
    change(&mut pull);
    fake.put_pull(REPO, pull);
}

const CONDITIONS: [(&str, Op, Change); 20] = [
    ("the default branch", Op::DefaultBranch, |fake, _| {
        fake.put_file(REPO, CONFIG_PATH, MOVED, CONFIG);
        fake.set_tip(REPO, "trunk", MOVED);
        fake.set_default_branch(REPO, "trunk");
    }),
    ("the config", Op::FileAt, |fake, _| {
        let merges = CONFIG.replace("autonomy: pr", "autonomy: merge");
        for tip in [TIP, &fake.branch_tip(REPO, "main").unwrap()] {
            fake.put_file(REPO, CONFIG_PATH, tip, &merges);
        }
    }),
    ("the required checks", Op::BranchRules, |fake, _| {
        main_requires(fake, &["lint", "suite"], false);
    }),
    (
        "whether main must be merged in",
        Op::BranchRules,
        |fake, _| {
            main_requires(fake, &["lint"], true);
        },
    ),
    ("the config's checks", Op::FileAt, |fake, _| {
        config_adds(fake, "[lint]", "[lint, suite]");
    }),
    ("the config's review", Op::FileAt, |fake, _| {
        config_adds(fake, "review: council", "review: off");
    }),
    ("the config's protected files", Op::FileAt, |fake, _| {
        let merge = "  review: council\n  merge: { protected: [src] }\n";
        config_adds(fake, "  review: council\n", merge);
    }),
    ("the config's instructors", Op::FileAt, |fake, _| {
        config_adds(fake, "[tom]", "[tom, ann]");
    }),
    ("who can bypass the rules", Op::Ruleset, |fake, _| {
        let ruleset = RulesetView {
            name: "main".into(),
            current_user_can_bypass: Some("always".into()),
        };
        fake.put_ruleset(REPO, RULESET, ruleset);
    }),
    (
        "the label that takes it out",
        Op::HasPullLabel,
        |fake, pr| {
            drop(fake.set_pull_label(REPO, pr, OUT_LABEL, true));
        },
    ),
    ("its own checks", Op::ActionsChecks, |fake, pr| {
        let failed = CheckStatus {
            name: "lint".into(),
            state: CheckState::Failed,
            conclusion: String::new(),
            url: Some(lint(pr)),
        };
        fake.put_actions_checks(REPO, &head(pr), vec![failed]);
    }),
    ("its issue", Op::Issue, |fake, pr| {
        fake.set_closed(REPO, issue_of(pr), true);
    }),
    ("its head", Op::PullToMerge, |fake, pr| {
        let branch = format!("fac/{}-1", issue_of(pr));
        let mut pull = FakePull::new(pr, &branch, MOVED);
        pull.pull.is_draft = false;
        fake.put_pull(REPO, pull);
    }),
    ("whether it is open", Op::PullToMerge, |fake, pr| {
        pull_becomes(fake, pr, |pull| pull.pull.open = false);
    }),
    ("whether it is a draft", Op::PullToMerge, |fake, pr| {
        pull_becomes(fake, pr, |pull| pull.pull.is_draft = true);
    }),
    ("the branch it merges into", Op::PullToMerge, |fake, pr| {
        pull_becomes(fake, pr, |pull| pull.pull.base_ref = "trunk".into());
    }),
    (
        "the repository it comes from",
        Op::PullToMerge,
        |fake, pr| {
            pull_becomes(fake, pr, |pull| pull.pull.cross_repository = true);
        },
    ),
    ("who opened it", Op::PullToMerge, |fake, pr| {
        let author = Actor {
            typename: Some("User".into()),
            login: "someone-else".into(),
        };
        fake.set_pull_author(REPO, pr, author);
    }),
    (
        "the run its check belongs to",
        Op::WorkflowRun,
        |fake, pr| {
            let of_another = WorkflowRun {
                event: "pull_request".into(),
                head_sha: head(pr),
                pulls: vec![RunPull {
                    number: 99,
                    base_ref: "main".into(),
                }],
                head_branch: Some("fac/95-1".into()),
                head_repo: Some(REPO.into()),
            };
            fake.put_workflow_run(REPO, &lint(pr), of_another);
        },
    ),
    ("its reviews", Op::ReviewState, |fake, pr| {
        let review = LatestReview {
            reviewer: Some("tom".into()),
            state: "CHANGES_REQUESTED".into(),
        };
        let asks = ReviewState {
            threads: Vec::new(),
            reviews: vec![review],
        };
        fake.put_review_state(REPO, pr, asks);
    }),
];

const FRONTS: [(fn() -> Queue, u64); 3] = [(alone, 12), (first, 12), (second, 13)];

#[test]
fn a_condition_that_changes_just_before_it_is_judged_again_stops_the_send() {
    for (opens, pr) in FRONTS {
        for (what, op, change) in CONDITIONS {
            let queue = changed_before_its_last_read(opens, pr, op, move |fake| change(fake, pr));
            assert_eq!(sent(&queue, pr), Vec::<String>::new(), "#{pr}, {what}");
            assert_eq!(merge_steps(&queue, pr), Vec::<String>::new(), "{what}");
        }
    }
}

#[test]
fn a_pull_request_and_rules_that_are_only_written_again_do_not_stop_the_send() {
    for (opens, pr) in FRONTS {
        let queue = changed_before_its_last_read(opens, pr, Op::PullToMerge, move |fake| {
            pull_becomes(fake, pr, |_| ());
        });
        assert_eq!(sent(&queue, pr).len(), 1, "#{pr}: {:?}", queue.steps(pr));
        let queue = changed_before_its_last_read(opens, pr, Op::BranchRules, |fake| {
            main_requires(fake, &["lint"], false);
        });
        assert_eq!(sent(&queue, pr).len(), 1, "#{pr}: {:?}", queue.steps(pr));
    }
}

type SettingsChange = fn(&mut SharedSettings);

fn factory_of(shared: &mut SharedSettings) -> &mut ProjectFactory {
    shared.project_factory.get_mut(&project_id()).unwrap()
}

const SETTINGS: [(&str, SettingsChange); 8] = [
    ("the queue is turned off", |shared| {
        factory_of(shared).merge_queue = MergeQueue::Off;
    }),
    ("the queue waits for a press", |shared| {
        factory_of(shared).merge_queue = MergeQueue::Press;
    }),
    ("the project's factory is turned off", |shared| {
        factory_of(shared).on = false;
    }),
    ("the project is paused", |shared| {
        factory_of(shared).paused = true;
    }),
    ("the project leaves the factory", |shared| {
        shared.project_factory.remove(&project_id());
    }),
    ("the fleet's factory is paused", |shared| {
        shared.factory = Some(FactorySettings {
            paused: true,
            ..FactorySettings::default()
        });
    }),
    ("this machine is paused", |shared| {
        shared.paused.insert(me());
    }),
    ("this machine may start no session", |shared| {
        let limits = Limits {
            max_sessions: 0,
            max_load_per_core: Limits::NO_MAX_LOAD_PER_CORE,
            min_free_disk: Limits::NO_MIN_FREE_DISK,
        };
        shared.limits.insert(me(), limits);
    }),
];

#[test]
fn a_setting_that_changes_just_before_it_is_judged_again_stops_the_send() {
    for (opens, pr) in FRONTS {
        for (what, change) in SETTINGS {
            let queue = opens();
            queue.settings_change.set(Some(change));
            queue.pass();
            assert!(queue.settings_change.get().is_none(), "{what}: not read");
            assert_eq!(sent(&queue, pr), Vec::<String>::new(), "#{pr}, {what}");
            assert_eq!(merge_steps(&queue, pr), Vec::<String>::new(), "{what}");
        }
    }
}

fn pressed(prs: &[u64]) -> Queue {
    let mut queue = that_wait(prs);
    queue.rig.settings.project.merge_queue = MergeQueue::Press;
    for pr in prs {
        queue.press(*pr, &["press"]);
    }
    queue.passes(1);
    queue
}

fn first_pressed() -> Queue {
    all_mergeable(pressed(&[12]), &[12])
}

fn second_pressed() -> Queue {
    let queue = all_mergeable(pressed(&[12, 13]), &[12]);
    queue.pass();
    assert_eq!(landed(&queue), [12], "{:?}", queue.steps(12));
    all_mergeable(queue, &[13])
}

#[test]
fn a_press_taken_back_just_before_the_record_is_read_again_stops_the_send() {
    let fronts: [(fn() -> Queue, u64); 2] = [(first_pressed, 12), (second_pressed, 13)];
    for (opens, pr) in fronts {
        let queue = changed_with_the_queue(opens, pr, Op::Ruleset, |queue| {
            let records = queue.rig.ledger.queue_records();
            move |_: &FakeGitHub| records.take_out(project_id(), &run_of(pr, 1)).unwrap()
        });
        assert_eq!(sent(&queue, pr), Vec::<String>::new(), "#{pr}");
        assert_eq!(merge_steps(&queue, pr), Vec::<String>::new());
    }
}

type RunChange = fn(u64) -> Event;

fn step(text: impl Into<String>) -> Event {
    Event::StepChanged { step: text.into() }
}

const RECORDED: [(&str, RunChange, &str); 5] = [
    (
        "the run is building again",
        |_| Event::StateChanged {
            from: State::PrOpen,
            to: State::Building,
        },
        NOT_AT_PR_OPEN,
    ),
    (
        "a conflict round is asked for",
        |_| step(Step::ConflictsAsked.to_string()),
        ROUND_WAITING,
    ),
    (
        "a feedback round is starting",
        |pr| Event::FeedbackRelaunching {
            n: 1,
            branch: format!("fac/{}-1", issue_of(pr)),
            items: vec!["900".into()],
            left: vec![],
            message: "Change it.".into(),
        },
        ROUND_WAITING,
    ),
    (
        "its gate passed another head",
        |_| step(format!("gate-passed {MOVED} 2")),
        "the head is not the one the gate passed",
    ),
    (
        "its review is not clean",
        |_| {
            step(format!(
                "council-ended 2 {}",
                COUNCIL.replacen("\"ready\":true", "\"ready\":false", 1)
            ))
        },
        "the project's review has not passed the head",
    ),
];

#[test]
fn a_run_record_that_changes_just_before_it_is_read_again_stops_the_send() {
    for (opens, pr) in FRONTS {
        for (what, change, why) in RECORDED {
            let queue = changed_with_the_queue(opens, pr, Op::HasPullLabel, |queue| {
                let ledger = queue.rig.ledger.clone();
                move |_: &FakeGitHub| {
                    let cause = Cause::new(CauseStep::Start, "test");
                    ledger.write(&run_of(pr, 1), &change(pr), &cause).unwrap();
                }
            });
            assert_eq!(sent(&queue, pr), Vec::<String>::new(), "#{pr}, {what}");
            assert_eq!(merge_steps(&queue, pr), Vec::<String>::new(), "{what}");
            let left = format!("queue-left {} {why}", head(pr));
            let steps = queue.steps(pr);
            assert!(steps.contains(&left), "{what}: {steps:?}");
        }
    }
}

#[test]
fn what_no_longer_holds_a_pull_request_does_not_stop_its_send_either() {
    let settled: [(&str, RunChange); 4] = [
        ("its reviewed files cannot be read", |_| {
            step(format!(
                "council-ended 2 {}",
                COUNCIL.replacen("3a31", "3a", 1)
            ))
        }),
        ("a criterion needs a person", |_| {
            step(
                r#"gate-receipt-needs-person 1 [{"criterion":"It works.","what":"a person opens the page"}]"#,
            )
        }),
        ("its criteria cannot be read", |_| {
            step("gate-receipt-needs-person 1 not json")
        }),
        ("a ruling settled a finding", |_| {
            step(
                r#"ruling-saved 1 https://github.com/rawphp/softfac/pull/12#issuecomment-88 [{"id":"F1","ruling":"wrong","reason":"already covered"}]"#,
            )
        }),
    ];
    for (opens, pr) in FRONTS {
        for (what, change) in settled {
            let queue = changed_with_the_queue(opens, pr, Op::HasPullLabel, |queue| {
                let ledger = queue.rig.ledger.clone();
                move |_: &FakeGitHub| {
                    let cause = Cause::new(CauseStep::Start, "test");
                    ledger.write(&run_of(pr, 1), &change(pr), &cause).unwrap();
                }
            });
            assert_eq!(sent(&queue, pr).len(), 1, "#{pr}, {what}");
        }
        let queue = changed_before_its_last_read(opens, pr, Op::ReviewState, move |fake| {
            let open = ReviewState {
                threads: vec![false],
                reviews: Vec::new(),
            };
            fake.put_review_state(REPO, pr, open);
        });
        assert_eq!(sent(&queue, pr).len(), 1, "#{pr}, an open review thread");
    }
}

#[test]
fn a_condition_github_does_not_answer_for_when_judged_again_stops_the_send() {
    for op in [
        Op::DefaultBranch,
        Op::FileAt,
        Op::BranchRules,
        Op::HasPullLabel,
        Op::ReviewState,
        Op::PullToMerge,
        Op::SquashMessage,
        Op::BranchTip,
    ] {
        let queue = changed_before_its_last_read(first, 12, op, move |fake| fake.fail(op, 1));
        assert_eq!(sent(&queue, 12), Vec::<String>::new(), "{op:?}");
        queue.try_pass().unwrap();
        assert_eq!(sent(&queue, 12).len(), 1, "{op:?}");
    }
}

#[test]
fn a_queue_turned_off_or_set_to_wait_for_a_press_since_the_pass_began_sends_nothing() {
    let queue = first();
    queue.turned_off_since(|| drop(queue.pass()));
    assert_eq!(sent(&queue, 12), Vec::<String>::new());
    let mut queue = first();
    queue.rig.settings.project.merge_queue = MergeQueue::Press;
    queue.pass();
    assert_eq!(sent(&queue, 12), Vec::<String>::new());
}

#[test]
fn a_tip_that_moves_just_before_the_last_read_does_not_stop_the_send() {
    for (opens, pr) in FRONTS {
        let queue = changed_before_its_last_read(opens, pr, Op::BranchTip, moves_main);
        assert_eq!(sent(&queue, pr).len(), 1, "{:?}", queue.steps(pr));
        assert!(queue.landed_as(pr).is_some(), "{:?}", queue.steps(pr));
    }
}

#[test]
fn every_condition_is_read_again_before_the_message_and_the_tip_and_nothing_is_built() {
    for (opens, pr) in FRONTS {
        let reads = reads_before_the_send(opens, pr);
        let message = reads.len() - 2;
        assert_eq!(reads[message..], [Op::SquashMessage, Op::BranchTip]);
        for (what, op, _) in CONDITIONS {
            let last = reads.iter().rposition(|read| *read == op);
            assert!(last.is_some_and(|last| last < message), "{what}: {reads:?}");
        }
        let builds = [Op::DeleteQueueRef];
        assert!(!reads.iter().any(|op| builds.contains(op)), "{reads:?}");
    }
}

fn merge_steps(queue: &Queue, pr: u64) -> Vec<String> {
    let mut steps = queue.rig.steps(&run_of(pr, 1));
    steps.retain(|step| step.starts_with("merge-"));
    steps
}

fn said(board: &Board) -> Option<&str> {
    board.line.as_ref()?.line.as_deref()
}

fn is_held(queue: &Queue, board: &Board, pr: u64, key: &str, text: &str) {
    let card = queue.card(board, pr);
    assert_eq!(card.state, RunQueueState::Person, "{:?}", queue.steps(pr));
    assert_eq!(keys(&card), [key]);
    assert_eq!(card.holds[0].text, text);
}

fn a_press_that_names_it_lets_it_merge(queue: &Queue, pr: u64, key: &str) {
    let sends = sent(queue, pr).len();
    queue.press(pr, &[]);
    queue.passes(2);
    let board = queue.pass();
    assert_eq!(queue.card(&board, pr).state, RunQueueState::Person);
    assert_eq!(sent(queue, pr).len(), sends);
    queue.press(pr, &[key]);
    queue.passes(2);
    assert!(queue.landed_as(pr).is_some(), "{:?}", queue.steps(pr));
    assert_eq!(sent(queue, pr).len(), sends + 1);
}

#[test]
fn the_send_is_written_first_and_carries_the_gated_head_and_foundrys_message() {
    let queue = first();
    let commits = [
        "fix: one\n\nBody.\n\nCo-authored-by: A <a@example.com>",
        "test: two\n\n  CO-AUTHORED-BY: B <b@example.com>\n",
    ];
    queue.rig.fake.put_commit_messages(REPO, 12, &commits);
    let ledger = queue.rig.ledger.clone();
    let written = Arc::new(std::sync::Mutex::new(Vec::new()));
    let told = written.clone();
    queue.rig.fake.before(Op::SquashMerge, move |_| {
        *told.lock().unwrap() = ledger.issue_events(REPO, issue_of(12).into()).unwrap();
    });
    queue.pass();
    let written = format!("{:?}", written.lock().unwrap());
    assert!(written.contains("merge-sent"), "{written}");
    assert!(!written.contains("merge-recorded"), "{written}");
    let message = "* fix: one\n\nBody.\n\n* test: two";
    assert_eq!(sent(&queue, 12), [format!("12 {} {message}", head(12))]);
    assert!(
        !sent(&queue, 12)[0]
            .to_lowercase()
            .contains("co-authored-by")
    );
}

#[test]
fn a_refusal_with_a_moved_tip_keeps_its_place_and_the_same_head_is_sent_again() {
    let queue = both();
    queue.config_at(MOVED, CONFIG);
    queue.rig.fake.move_tip_during_send(REPO, "main", MOVED);
    let board = queue.pass();
    assert_eq!(landed(&queue), [13]);
    let card = queue.card(&board, 12);
    assert_eq!((card.state, card.place), (RunQueueState::Waiting, Some(1)));
    assert!(!queue.words(12).contains(&"queue-held".to_owned()));
    queue.pass();
    let sends = sent(&queue, 12);
    assert_eq!(sends.len(), 2);
    assert_eq!(sends[0], sends[1]);
    assert!(queue.landed_as(12).is_some());
}

#[test]
fn any_other_refusal_waits_for_a_person_with_githubs_reason() {
    let queue = both();
    queue
        .rig
        .fake
        .refuse_merge(REPO, 12, "At least 1 approving review is required");
    let board = queue.passes(2);
    let text = "GitHub refused the merge: At least 1 approving review is required";
    is_held(&queue, &board, 12, "merge-refused:1", text);
    queue.passes(2);
    assert!(queue.landed_as(13).is_some(), "{:?}", queue.steps(13));
    assert_eq!(sent(&queue, 12).len(), 1);
    queue.rig.fake.accept_merge(REPO, 12);
    a_press_that_names_it_lets_it_merge(&queue, 12, "merge-refused:1");
}

#[test]
fn a_lost_answer_to_a_merge_that_was_not_made_waits_for_a_person() {
    let queue = both();
    queue.rig.fake.fail(Op::SquashMerge, 1);
    queue.try_pass().unwrap();
    let board = queue.passes(2);
    let text = "GitHub did not say whether it merged.";
    is_held(&queue, &board, 12, "answer-lost:1", text);
    queue.passes(2);
    assert!(queue.landed_as(13).is_some(), "{:?}", queue.steps(13));
    assert_eq!(sent(&queue, 12).len(), 1);
    a_press_that_names_it_lets_it_merge(&queue, 12, "answer-lost:1");
}

#[test]
fn a_lost_answer_to_a_merge_that_was_made_is_read_back_and_never_sent_again() {
    let queue = both();
    queue.rig.fake.lose(Op::SquashMerge, 1);
    queue.try_pass().unwrap();
    queue.passes(2);
    let landed = queue.landed_as(12).unwrap();
    let recorded = format!("merge-recorded {} {landed}", head(12));
    assert!(merge_steps(&queue, 12).contains(&recorded));
    assert_eq!(sent(&queue, 12).len(), 1);
    assert_eq!(comments(&queue, 12), [council::merged_text(&landed)]);
}

fn comments(queue: &Queue, pr: u64) -> Vec<String> {
    let written = queue.rig.fake.comments_on(REPO, pr);
    let bodies = written.into_iter().map(|comment| comment.body);
    let first_lines = bodies.map(|body| body.lines().next().unwrap_or_default().to_owned());
    first_lines
        .filter(|line| line.starts_with("The factory merged"))
        .collect()
}

fn stops(queue: &mut Queue) {
    let stopped = catch_unwind(AssertUnwindSafe(|| queue.try_pass()));
    let told = stopped.unwrap_err();
    assert!(told.downcast_ref::<Stopped>().is_some());
    queue.restart();
}

fn passes_with_faults(queue: &Queue, passes: u32) {
    for _ in 0..passes {
        queue.later(MINUTE / 2);
        queue.try_pass().unwrap();
    }
}

#[test]
fn a_coordinator_stopped_at_the_send_never_sends_that_head_twice() {
    let mut queue = both();
    queue.rig.fake.stop_before(Op::SquashMerge);
    stops(&mut queue);
    assert_eq!(sent(&queue, 12), Vec::<String>::new());
    assert_eq!(merge_steps(&queue, 12).len(), 1);
    let board = queue.passes(3);
    let text = "GitHub did not say whether it merged.";
    is_held(&queue, &board, 12, "answer-lost:1", text);
    assert_eq!(sent(&queue, 12), Vec::<String>::new());

    let mut queue = both();
    queue.rig.fake.stop_after(Op::SquashMerge);
    stops(&mut queue);
    let landed = queue.landed_as(12).unwrap();
    assert_eq!(merge_steps(&queue, 12).len(), 1);
    queue.passes(3);
    assert_eq!(sent(&queue, 12).len(), 1);
    let recorded = format!("merge-recorded {} {landed}", head(12));
    assert!(merge_steps(&queue, 12).contains(&recorded));
    assert_eq!(comments(&queue, 12), [council::merged_text(&landed)]);
}

#[test]
fn a_coordinator_that_loses_its_turn_before_any_step_leaves_a_state_the_next_one_finishes() {
    let mut merged = 0;
    let mut waited = 0;
    for turns in 0..200 {
        let mut queue = both();
        queue.rig.guard = Box::new(HeldFor::new(turns));
        let ended = queue.try_pass();
        queue.restart();
        passes_with_faults(&queue, 3);
        let sends = sent(&queue, 12).len();
        assert!(sends <= 1, "{turns}: {sends}");
        match queue.landed_as(12) {
            Some(landed) => {
                merged += 1;
                let posted = comments(&queue, 12);
                assert_eq!(posted, [council::merged_text(&landed)], "{turns}");
                assert!(
                    queue
                        .landed_as(13)
                        .is_none_or(|_| sent(&queue, 13).len() == 1)
                );
            }
            None => {
                waited += 1;
                let board = queue.pass();
                let text = "GitHub did not say whether it merged.";
                is_held(&queue, &board, 12, "answer-lost:1", text);
                assert_eq!(sends, 0, "{turns}");
            }
        }
        if ended.is_ok() {
            assert!(merged > 1 && turns > 4, "{turns}: {merged}, {waited}");
            return;
        }
    }
    panic!("the pass never ended: {merged}, {waited}");
}

#[test]
fn a_coordinator_that_loses_its_turn_around_a_refusal_never_sends_that_head_again() {
    let reason = "At least 1 approving review is required";
    let refused = format!("GitHub refused the merge: {reason}");
    let mut held = BTreeSet::new();
    for turns in 0..200 {
        let mut queue = both();
        queue.rig.fake.refuse_merge(REPO, 12, reason);
        queue.rig.guard = Box::new(HeldFor::new(turns));
        let ended = queue.try_pass();
        let steps = merge_steps(&queue, 12);
        queue.restart();
        if !steps.is_empty() {
            queue.main_is_at(MOVED);
            queue.main_says(MOVED, "success");
        }
        passes_with_faults(&queue, 4);
        let board = queue.pass();
        assert!(sent(&queue, 12).len() <= 1, "{turns}");
        let card = queue.card(&board, 12);
        assert_eq!(card.state, RunQueueState::Person, "{turns}: {steps:?}");
        let shown: Vec<_> = card.holds.iter().map(|hold| hold.text.as_str()).collect();
        match keys(&card)[..] {
            ["merge-refused:1"] => assert_eq!(shown, [refused.as_str()], "{turns}"),
            ["answer-lost:1"] => assert_eq!(shown, [NOT_SAID], "{turns}"),
            ref other => panic!("{turns}: {other:?}"),
        }
        held.insert((!steps.is_empty(), keys(&card)[0].to_owned()));
        if ended.is_ok() {
            let kept = |key: &str| held.contains(&(true, key.to_owned()));
            assert!(kept("merge-refused:1") && kept("answer-lost:1"), "{held:?}");
            return;
        }
    }
    panic!("the pass never ended: {held:?}");
}

#[test]
fn a_comment_that_was_posted_is_never_posted_again() {
    let faults: [fn(&FakeGitHub); 2] = [
        |fake| fake.lose(Op::CouncilPost, 1),
        |fake| fake.fail(Op::CouncilPost, 1),
    ];
    for fault in faults {
        let queue = both();
        fault(&queue.rig.fake);
        queue.try_pass().unwrap();
        passes_with_faults(&queue, 3);
        let landed = queue.landed_as(12).unwrap();
        let text = council::merged_text(&landed);
        assert!(text.contains(&format!("git revert {landed}")));
        assert_eq!(comments(&queue, 12), [text]);
    }
    for stop in [FakeGitHub::stop_before, FakeGitHub::stop_after] {
        let mut queue = both();
        stop(&queue.rig.fake, Op::CouncilPost);
        stops(&mut queue);
        passes_with_faults(&queue, 3);
        let landed = queue.landed_as(12).unwrap();
        assert_eq!(comments(&queue, 12), [council::merged_text(&landed)]);
    }
}

fn a_person_merges(queue: &Queue, pr: u64) -> String {
    let fake = &queue.rig.fake;
    let merged = fake.quietly(|| fake.squash_merge(REPO, pr, &head(pr), "by hand"));
    assert!(matches!(merged, Ok(SquashMerge::Merged { .. })));
    queue.landed_as(pr).unwrap()
}

#[test]
fn a_merge_a_person_makes_by_hand_holds_up_nobody_and_blames_nobody() {
    let queue = that_wait(&[12, 13, 14]);
    queue.passes(1);
    a_person_merges(&queue, 13);
    let queue = all_mergeable(queue, &[12, 14]);
    queue.passes(2);
    for pr in [12, 14] {
        assert_eq!(sent(&queue, pr).len(), 1, "{:?}", queue.steps(pr));
        assert!(queue.landed_as(pr).is_some(), "{:?}", queue.steps(pr));
        let blamed = ["queue-sent-back", "queue-held"];
        let words = queue.words(pr);
        assert!(!words.iter().any(|word| blamed.contains(&word.as_str())));
    }
    assert_eq!(sent(&queue, 13), Vec::<String>::new());
}

mod after_a_send_with_no_answer {
    use super::*;
    use crate::factory::github::{IssueSnapshot, SnapshotIssue};

    fn queue_is(queue: &mut Queue, mode: MergeQueue) {
        queue.rig.settings.project.merge_queue = mode;
    }

    fn all_steps(queue: &Queue, pr: u64) -> Vec<String> {
        queue.rig.steps(&run_of(pr, 1))
    }

    fn at(steps: &[String], step: &str) -> usize {
        let found = steps.iter().position(|one| one.starts_with(step));
        found.unwrap_or_else(|| panic!("no {step}: {steps:?}"))
    }

    #[test]
    fn a_lost_send_the_queue_was_turned_off_after_still_needs_a_press_when_it_is_on_again() {
        let mut queue = first();
        queue.rig.fake.fail(Op::SquashMerge, 1);
        queue.try_pass().unwrap();
        queue_is(&mut queue, MergeQueue::Off);
        queue.passes(2);
        let steps = all_steps(&queue, 12);
        let held = format!("merge-held {}", head(12));
        assert!(at(&steps, &held) < at(&steps, "queue-left "), "{steps:?}");
        queue_is(&mut queue, MergeQueue::Auto);
        let board = queue.passes(3);
        is_held(&queue, &board, 12, "answer-lost:1", NOT_SAID);
        assert_eq!(sent(&queue, 12).len(), 1);
        a_press_that_names_it_lets_it_merge(&queue, 12, "answer-lost:1");
    }

    #[test]
    fn a_lost_send_taken_out_by_the_pass_that_reads_it_back_still_needs_a_press() {
        let queue = first();
        queue.rig.fake.fail(Op::SquashMerge, 1);
        queue.try_pass().unwrap();
        let label = |out| {
            let fake = &queue.rig.fake;
            fake.quietly(|| fake.set_pull_label(REPO, 12, OUT_LABEL, out))
        };
        label(true).unwrap();
        queue.passes(2);
        assert!(queue.words(12).contains(&"queue-left".to_owned()));
        label(false).unwrap();
        let board = queue.passes(3);
        is_held(&queue, &board, 12, "answer-lost:1", NOT_SAID);
        assert_eq!(sent(&queue, 12).len(), 1);
        a_press_that_names_it_lets_it_merge(&queue, 12, "answer-lost:1");
    }

    #[test]
    fn a_merge_made_before_the_queue_was_turned_off_is_recorded_and_commented_once() {
        let faults: [(&[Op], usize); 3] =
            [(&[], 1), (&[Op::PullToMerge], 1), (&[Op::CouncilPost], 2)];
        for (fails, posts) in faults {
            let mut queue = both();
            queue.rig.fake.lose(Op::SquashMerge, 1);
            queue.try_pass().unwrap();
            queue_is(&mut queue, MergeQueue::Off);
            for op in fails {
                queue.rig.fake.fail(*op, 1);
            }
            passes_with_faults(&queue, 5);
            let landed = queue.landed_as(12).unwrap();
            let steps = merge_steps(&queue, 12);
            let recorded = format!("merge-recorded {} {landed}", head(12));
            assert!(steps.contains(&recorded), "{fails:?}: {steps:?}");
            let text = council::merged_text(&landed);
            assert_eq!(comments(&queue, 12), [text], "{fails:?}");
            assert_eq!(queue.calls(Op::CouncilPost).len(), posts, "{fails:?}");
            assert_eq!(sent(&queue, 12).len(), 1, "{fails:?}");
            let calls = queue.rig.fake.calls().len();
            passes_with_faults(&queue, 2);
            assert_eq!(queue.rig.fake.calls().len(), calls, "{fails:?}");
        }
    }

    #[test]
    fn a_comment_tried_by_the_runs_own_step_waits_a_pass_and_is_then_posted_by_the_queue() {
        for mode in [MergeQueue::Auto, MergeQueue::Off] {
            let mut queue = both();
            queue.rig.fake.lose(Op::SquashMerge, 1);
            queue.try_pass().unwrap();
            queue_is(&mut queue, mode);
            queue.rig.fake.fail(Op::CouncilPost, 1);
            let run = queue.run(12);
            for _ in 0..2 {
                let events = queue.rig.ledger.read(&run).unwrap();
                let settings = || Ok(queue.newest());
                runs::merging::next_step(&queue.rig.ctx(), &run, &events, &settings, me()).unwrap();
            }
            let commented = |queue: &Queue| {
                let posts = queue.calls(Op::CouncilPost).into_iter();
                let on_it = posts.filter(|post| post.starts_with("12 ")).count();
                (on_it, comments(queue, 12).len())
            };
            assert_eq!(commented(&queue), (1, 0), "{mode:?}");
            passes_with_faults(&queue, 1);
            assert_eq!(commented(&queue), (1, 0), "{mode:?}: the same pass");
            passes_with_faults(&queue, 3);
            assert_eq!(commented(&queue), (2, 1), "{mode:?}: a later pass");
        }
    }

    #[test]
    fn a_send_not_made_before_the_queue_was_turned_off_is_held_and_then_leaves() {
        for read_fails in [false, true] {
            let mut queue = both();
            queue.rig.fake.fail(Op::SquashMerge, 1);
            queue.try_pass().unwrap();
            queue_is(&mut queue, MergeQueue::Off);
            if read_fails {
                queue.rig.fake.fail(Op::PullToMerge, 1);
                passes_with_faults(&queue, 1);
                let words = queue.words(12);
                assert!(!words.contains(&"queue-left".to_owned()), "{words:?}");
            }
            passes_with_faults(&queue, 3);
            let steps = all_steps(&queue, 12);
            let held = format!("merge-held {}", head(12));
            assert!(at(&steps, &held) < at(&steps, "queue-left "), "{steps:?}");
            assert_eq!(queue.landed_as(12), None);
            assert_eq!(sent(&queue, 12).len(), 1);
        }
    }

    #[test]
    fn nothing_is_sent_while_github_has_not_said_what_a_send_did() {
        for made in [false, true] {
            let queue = both();
            let fake = &queue.rig.fake;
            if made {
                fake.lose(Op::SquashMerge, 1);
            } else {
                fake.fail(Op::SquashMerge, 1);
            }
            queue.try_pass().unwrap();
            fake.fail(Op::PullToMerge, 1);
            queue.later(MINUTE / 2);
            let board = queue.try_pass().unwrap();
            assert_eq!(said(&board), Some("Waiting for GitHub to answer"));
            assert_eq!(queue.calls(Op::SquashMerge).len(), 1, "made: {made}");
            queue.pass();
            assert_eq!(sent(&queue, 12).len(), 1, "made: {made}");
            if made {
                let landed = queue.landed_as(12).unwrap();
                let recorded = format!("merge-recorded {} {landed}", head(12));
                assert!(merge_steps(&queue, 12).contains(&recorded));
            } else {
                is_held(&queue, &queue.pass(), 12, "answer-lost:1", NOT_SAID);
                assert_eq!(sent(&queue, 12).len(), 1);
            }
        }
    }

    #[test]
    fn on_a_red_tip_a_lost_answer_sends_no_other_pull_request_in_the_same_pass() {
        for red in [false, true] {
            let queue = both();
            if red {
                queue.main_says(TIP, "failure");
            }
            queue.rig.fake.fail(Op::SquashMerge, 1);
            queue.try_pass().unwrap();
            assert_eq!(sent(&queue, 12).len(), 1, "red: {red}");
            assert_eq!(sent(&queue, 13), Vec::<String>::new(), "red: {red}");
        }
    }

    #[test]
    fn a_refusal_is_judged_by_the_tip_it_met_and_not_by_one_that_moves_later() {
        for tip_unread in [false, true] {
            let queue = first();
            let reason = "At least 1 approving review is required";
            queue.rig.fake.refuse_merge(REPO, 12, reason);
            if tip_unread {
                let unread = |fake: &FakeGitHub| fake.fail(Op::BranchTip, 1);
                queue.rig.fake.before(Op::SquashMerge, unread);
            }
            queue.try_pass().unwrap();
            queue.main_is_at(MOVED);
            queue.main_says(MOVED, "success");
            let board = queue.passes(3);
            let text = format!("GitHub refused the merge: {reason}");
            is_held(&queue, &board, 12, "merge-refused:1", &text);
            assert_eq!(sent(&queue, 12).len(), 1);
            assert!(
                queue
                    .steps(12)
                    .iter()
                    .any(|step| step.starts_with("queue-refused "))
            );
            queue.rig.fake.accept_merge(REPO, 12);
            a_press_that_names_it_lets_it_merge(&queue, 12, "merge-refused:1");
        }
    }

    #[test]
    fn a_refusal_in_other_words_keeps_its_place_when_the_tip_is_read_moved() {
        let queue = both();
        queue.config_at(MOVED, CONFIG);
        let reason = "Required status check \"check\" is expected";
        queue.rig.fake.refuse_merge(REPO, 12, reason);
        let moved = |fake: &FakeGitHub| fake.set_tip(REPO, "main", MOVED);
        queue.rig.fake.before(Op::SquashMerge, moved);
        queue.try_pass().unwrap();
        queue.main_says(MOVED, "success");
        queue.rig.fake.accept_merge(REPO, 12);
        queue.passes(2);
        assert!(!queue.words(12).contains(&"queue-held".to_owned()));
        queue.passes(2);
        assert!(queue.landed_as(12).is_some(), "{:?}", queue.steps(12));
        assert_eq!(sent(&queue, 12).len(), 2);
    }

    #[test]
    fn a_refusal_whose_pull_request_cannot_be_read_then_is_read_again_on_the_next_pass() {
        let queue = both();
        let reason = "Pull Request is not mergeable";
        queue.rig.fake.refuse_merge(REPO, 12, reason);
        let unread = |fake: &FakeGitHub| fake.fail(Op::PullToMerge, 1);
        queue.rig.fake.before(Op::SquashMerge, unread);
        queue.try_pass().unwrap();
        assert!(!queue.words(12).contains(&"queue-held".to_owned()));
        assert_eq!(landed(&queue), [13]);
        queue.rig.fake.accept_merge(REPO, 12);
        queue.pass();
        assert!(queue.landed_as(12).is_some(), "{:?}", queue.steps(12));
        assert_eq!(sent(&queue, 12).len(), 2);
    }

    #[test]
    fn a_refusal_that_says_the_tip_moved_keeps_its_place_when_the_tip_is_not_read() {
        let queue = both();
        queue.config_at(MOVED, CONFIG);
        queue.rig.fake.move_tip_during_send(REPO, "main", MOVED);
        let unread = |fake: &FakeGitHub| fake.fail(Op::BranchTip, 1);
        queue.rig.fake.before(Op::SquashMerge, unread);
        queue.try_pass().unwrap();
        queue.main_says(MOVED, "success");
        queue.passes(2);
        assert!(!queue.words(12).contains(&"queue-held".to_owned()));
        queue.passes(2);
        assert!(queue.landed_as(12).is_some(), "{:?}", queue.steps(12));
        assert_eq!(sent(&queue, 12).len(), 2);
    }

    #[test]
    fn an_issue_closed_since_the_passs_snapshot_stops_the_send() {
        let issue = issue_of(12);
        let mut queue = both();
        queue.rig.snapshot = Some(Arc::new(IssueSnapshot {
            read_at: std::time::Duration::ZERO,
            label_writes: 0,
            issues: vec![SnapshotIssue {
                number: issue.into(),
                title: "Make it faster".into(),
                body: "Do the thing.".into(),
                updated_at: LABELED_AT.into(),
                author: Some("tom".into()),
                assignees: vec![LOGIN.into()],
                labels: vec!["factory:pr-open".into()],
            }],
            cut: false,
        }));
        queue.rig.fake.set_closed(REPO, issue, true);
        queue.pass();
        assert_eq!(sent(&queue, 12), Vec::<String>::new());
        assert!(
            queue.last_step(12).starts_with("queue-left "),
            "{:?}",
            queue.steps(12)
        );
    }
}

mod a_conflict {
    use super::*;

    fn conflicting() -> Queue {
        let queue = Queue::with(&[12]);
        github_says(&queue, 12, Mergeable::Conflicting);
        queue
    }

    fn sent_back(queue: &Queue) -> Vec<String> {
        let mut steps = queue.rig.steps(&run_of(12, 1));
        steps.retain(|step| {
            step.starts_with("queue-sent-back") || step.starts_with("resolve-conflicts-asked")
        });
        steps
    }

    fn reads(op: Op) -> usize {
        let queue = conflicting();
        let begun = queue.calls(op).len();
        queue.pass();
        assert_eq!(sent_back(&queue).len(), 2, "{:?}", queue.steps(12));
        queue.calls(op).len() - begun
    }

    #[test]
    fn asks_for_no_round_once_a_setting_has_changed() {
        for (what, change) in SETTINGS {
            let queue = conflicting();
            queue.settings_change.set(Some(change));
            queue.pass();
            assert!(queue.settings_change.get().is_none(), "{what}: not read");
            assert_eq!(sent_back(&queue), Vec::<String>::new(), "{what}");
        }
    }

    #[test]
    fn asks_for_no_round_once_a_condition_has_changed() {
        for (what, op, change) in CONDITIONS {
            let nth = reads(op);
            assert!(nth > 0, "{what}: {op:?} is not read");
            let queue = conflicting();
            before_call(&queue.rig.fake, op, nth, move |fake| change(fake, 12));
            drop(queue.try_pass());
            assert_eq!(queue.calls(op).len(), nth, "{what}");
            assert_eq!(sent_back(&queue), Vec::<String>::new(), "{what}");
        }
    }

    #[test]
    fn of_a_head_that_did_not_join_asks_for_no_round() {
        let nth = reads(Op::PullToMerge);
        let queue = conflicting();
        let changed = Arc::new(AtomicBool::new(false));
        let told = changed.clone();
        before_call(&queue.rig.fake, Op::PullToMerge, nth - 1, move |fake| {
            let joined = fake.pull_request(REPO, 12).unwrap().unwrap();
            let mut other = joined.clone();
            other.head_sha = MOVED.into();
            fake.set_pull(REPO, other);
            fake.before(Op::PullToMerge, move |fake| fake.set_pull(REPO, joined));
            told.store(true, Ordering::SeqCst);
        });
        queue.pass();
        assert!(changed.load(Ordering::SeqCst));
        assert_eq!(sent_back(&queue), Vec::<String>::new());
    }
}

mod the_council_gate {
    use super::*;
    use foundry_proto::settings::CouncilGate;

    fn follows(mut queue: Queue, gate: CouncilGate) -> Queue {
        config_adds(&queue.rig.fake, "review: council", "review_gate: true");
        factory_of(&mut queue.shared).council_gate = Some(gate);
        queue
    }

    #[test]
    fn a_passed_member_is_merged_while_the_file_follows_the_gate() {
        for gate in [CouncilGate::Advises, CouncilGate::Decides] {
            let queue = follows(first(), gate);
            queue.pass();
            assert_eq!(sent(&queue, 12).len(), 1, "{gate:?}: {:?}", queue.steps(12));
            assert_eq!(landed(&queue), [12], "{gate:?}");
        }
    }

    #[test]
    fn a_gate_that_changes_just_before_it_is_judged_again_holds_the_merge_for_that_pass() {
        let mut queue = follows(first(), CouncilGate::Advises);
        queue.settings_change.set(Some(|shared| {
            factory_of(shared).council_gate = Some(CouncilGate::Decides);
        }));
        queue.pass();
        assert!(queue.settings_change.get().is_none());
        assert_eq!(sent(&queue, 12), Vec::<String>::new());
        assert_eq!(merge_steps(&queue, 12), Vec::<String>::new());
        factory_of(&mut queue.shared).council_gate = Some(CouncilGate::Decides);
        queue.pass();
        assert_eq!(landed(&queue), [12], "{:?}", queue.steps(12));
    }
}
