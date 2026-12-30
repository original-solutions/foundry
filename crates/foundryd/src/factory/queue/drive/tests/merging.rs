use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::AtomicBool;

use foundry_proto::factory::{FactorySettings, MergeQueue};
use foundry_proto::settings::Limits;

use super::landing::OTHER_TREE;
use super::*;
use crate::factory::council;
use crate::factory::github::fake::{FakeGitHub, FakeMerge, Stopped};
use crate::factory::github::{
    Actor, ComparedFile, Comparison, LatestReview, ReviewState, SquashMerge, TreeCommit, Word,
    WordsRead,
};
use crate::factory::ledger::events::{Cause, CauseStep};
use crate::factory::queue::entry::{NOT_AT_PR_OPEN, ROUND_WAITING};
use crate::factory::queue_records::OUT_LABEL;
use crate::factory::runs::{self, testing::HeldFor};

const THIRD_TREE: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const WAITING_13: &str = "Waiting for GitHub to merge #13 onto main";
const CONFIG_PATH: &str = ".dw/config.yml";
const PAST: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";
const LANDED_UNTESTED: &str = "#12 landed on a commit it was not tested on";
const NOT_SAID: &str = "GitHub did not say whether it merged.";

fn first() -> Queue {
    let queue = Queue::with(&[12]);
    queue.passes(1);
    queue.candidate_says(12, "success");
    queue
}

fn both() -> Queue {
    let queue = Queue::with(&[12, 13]);
    queue.passes(2);
    queue.candidate_says(12, "success");
    queue.candidate_says(13, "success");
    queue
}

fn second() -> Queue {
    let queue = both();
    queue.pass();
    assert!(queue.landed_as(12).is_some(), "{:?}", queue.steps(12));
    assert_eq!(queue.landed_as(13), None);
    queue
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

const CONDITIONS: [(&str, Op, Change); 23] = [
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
    ("its review threads", Op::ReviewState, |fake, pr| {
        let open = ReviewState {
            threads: vec![false],
            reviews: Vec::new(),
        };
        fake.put_review_state(REPO, pr, open);
    }),
    ("an instructor's words", Op::InstructorWords, |fake, pr| {
        let word = Word {
            key: "comment:1".into(),
            text: "An instructor commented on it.".into(),
        };
        let words = WordsRead {
            words: vec![word],
            ready_shown: true,
        };
        fake.put_instructor_words(REPO, pr, words);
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
    (
        "whether its words can be dated",
        Op::InstructorWords,
        |fake, pr| {
            let words = WordsRead {
                words: Vec::new(),
                ready_shown: false,
            };
            fake.put_instructor_words(REPO, pr, words);
        },
    ),
];

const FRONTS: [(fn() -> Queue, u64); 2] = [(first, 12), (second, 13)];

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

fn first_pressed() -> Queue {
    let mut queue = Queue::with(&[12]);
    queue.rig.settings.project.merge_queue = MergeQueue::Press;
    queue.press(12, &[]);
    queue.passes(1);
    queue.candidate_says(12, "success");
    queue
}

fn second_pressed() -> Queue {
    let mut queue = Queue::with(&[12, 13]);
    queue.rig.settings.project.merge_queue = MergeQueue::Press;
    queue.press(12, &[]);
    queue.press(13, &[]);
    queue.passes(2);
    queue.candidate_says(12, "success");
    queue.candidate_says(13, "success");
    queue.pass();
    assert!(queue.landed_as(12).is_some(), "{:?}", queue.steps(12));
    queue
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

const RECORDED: [(&str, RunChange, &str); 9] = [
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
    (
        "its reviewed files cannot be read",
        |_| {
            step(format!(
                "council-ended 2 {}",
                COUNCIL.replacen("3a31", "3a", 1)
            ))
        },
        "The files its review read could not be read.",
    ),
    (
        "a criterion needs a person",
        |_| {
            step(
                r#"gate-receipt-needs-person 1 [{"criterion":"It works.","what":"a person opens the page"}]"#,
            )
        },
        "The criterion \"It works.\" needs a person: a person opens the page",
    ),
    (
        "its criteria cannot be read",
        |_| step("gate-receipt-needs-person 1 not json"),
        "The criteria that need a person could not be read.",
    ),
    (
        "a ruling settled a finding",
        |_| {
            step(
                r#"ruling-saved 1 https://github.com/rawphp/softfac/pull/12#issuecomment-88 [{"id":"F1","ruling":"wrong","reason":"already covered"}]"#,
            )
        },
        "Ruling 1 of attempt 1 settled the finding F1.",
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
fn what_the_candidate_changes_is_judged_again_before_the_send() {
    let compared = |path: &str, complete| Comparison {
        files: vec![ComparedFile {
            filename: path.into(),
            previous_filename: None,
            status: "modified".into(),
        }],
        complete,
        holds_base: true,
    };
    for (opens, pr) in FRONTS {
        for comparison in [
            compared(".github/workflows/check.yml", true),
            compared("src/lib.rs", false),
        ] {
            let queue = changed_with_the_queue(opens, pr, Op::HasPullLabel, |queue| {
                let (_, commit, _, on) = queue.built(pr).unwrap();
                let reads = queue.rig.reads.clone();
                move |fake: &FakeGitHub| {
                    reads.lock().unwrap().queue.compared.clear();
                    fake.put_comparison(REPO, &on, &commit, comparison);
                }
            });
            assert_eq!(sent(&queue, pr), Vec::<String>::new(), "#{pr}");
            assert_eq!(merge_steps(&queue, pr), Vec::<String>::new());
        }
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
    queue.tests_only(|| drop(queue.pass()));
    assert_eq!(sent(&queue, 12), Vec::<String>::new());
    let mut queue = first();
    queue.rig.settings.project.merge_queue = MergeQueue::Press;
    queue.pass();
    assert_eq!(sent(&queue, 12), Vec::<String>::new());
}

#[test]
fn a_landing_tree_that_changes_just_before_it_is_read_stops_the_send() {
    let queue = changed_before_its_last_read(second, 13, Op::MergeIntoQueueRef, |fake| {
        let tip = fake.branch_tip(REPO, "main").unwrap();
        let other = FakeMerge::Tree(OTHER_TREE.into());
        fake.put_merge(REPO, &tip, &head(13), other);
    });
    assert_eq!(sent(&queue, 13), Vec::<String>::new());
}

#[test]
fn a_tip_that_moves_just_before_the_last_read_stops_the_send() {
    for (opens, pr) in FRONTS {
        let queue = changed_before_its_last_read(opens, pr, Op::BranchTip, moves_main);
        assert_eq!(sent(&queue, pr), Vec::<String>::new());
        queue.main_says(MOVED, "success");
        let before = queue.built(pr).unwrap().0;
        queue.passes(2);
        let (k, _, _, on) = queue.built(pr).unwrap();
        assert_eq!((k, on.as_str()), (before + 1, MOVED));
        queue.candidate_says(pr, "success");
        queue.pass();
        assert_eq!(sent(&queue, pr).len(), 1);
    }
}

#[test]
fn the_conditions_are_read_first_then_the_landing_tree_and_the_tip_last() {
    let last = |reads: &[Op], op: Op| reads.iter().rposition(|read| *read == op);
    let first_ = reads_before_the_send(first, 12);
    assert!(!first_.contains(&Op::MergeIntoQueueRef), "{first_:?}");
    assert_eq!(first_.last(), Some(&Op::BranchTip));
    assert!(last(&first_, Op::PullToMerge) < last(&first_, Op::BranchTip));
    let reads = reads_before_the_send(second, 13);
    let landing = last(&reads, Op::MergeIntoQueueRef).unwrap();
    for (what, op, _) in CONDITIONS {
        assert!(last(&reads, op) < Some(landing), "{what}: {reads:?}");
    }
    assert_eq!(
        reads[landing - 1..],
        [
            Op::CreateQueueRef,
            Op::MergeIntoQueueRef,
            Op::DeleteQueueRef,
            Op::BranchTip
        ]
    );
}

#[test]
fn the_landing_merge_is_made_at_the_tip_on_its_own_ref_which_is_deleted() {
    let queue = second();
    let tip = queue.rig.fake.branch_tip(REPO, "main").unwrap();
    queue.pass();
    assert_eq!(sent(&queue, 13).len(), 1);
    let scratch = "foundry-queue-build/13-1-tip";
    let made = queue.calls(Op::CreateQueueRef);
    assert_eq!(made.last(), Some(&format!("{scratch} {tip}")), "{made:?}");
    let merged = queue.calls(Op::MergeIntoQueueRef);
    let asked = merged.last().unwrap();
    assert!(
        asked.contains(scratch) && asked.contains(&head(13)),
        "{asked}"
    );
    let deleted = queue.calls(Op::DeleteQueueRef);
    assert!(deleted.iter().any(|line| line == scratch), "{deleted:?}");
    assert!(!queue.refs().contains(&scratch.to_owned()));
}

fn merge_steps(queue: &Queue, pr: u64) -> Vec<String> {
    let mut steps = queue.rig.steps(&run_of(pr, 1));
    steps.retain(|step| step.starts_with("merge-"));
    steps
}

fn landing_gets(queue: &Queue, pr: u64, answer: FakeMerge) {
    let tip = queue.rig.fake.branch_tip(REPO, "main").unwrap();
    queue.rig.fake.put_merge(REPO, &tip, &head(pr), answer);
}

fn said(board: &Board) -> Option<&str> {
    board.line.as_ref()?.line.as_deref()
}

#[test]
fn a_landing_merge_with_no_answer_or_a_server_error_is_asked_again_on_the_next_pass() {
    let faults: [fn(&Queue); 2] = [
        |queue| landing_gets(queue, 13, FakeMerge::NoAnswer),
        |queue| queue.rig.fake.fail(Op::MergeIntoQueueRef, 2),
    ];
    for fault in faults {
        let queue = second();
        fault(&queue);
        queue.try_pass().unwrap();
        queue.later(MINUTE / 2);
        let board = queue.try_pass().unwrap();
        assert_eq!(said(&board), Some(WAITING_13));
        assert_eq!(sent(&queue, 13), Vec::<String>::new());
        queue.rig.fake.forget_merges(REPO);
        queue.later(MINUTE / 2);
        queue.pass();
        assert_eq!(sent(&queue, 13).len(), 1, "{:?}", queue.steps(13));
        assert_ne!(said(&queue.pass()), Some(WAITING_13));
    }
}

fn is_held(queue: &Queue, board: &Board, pr: u64, key: &str, text: &str) {
    let card = queue.card(board, pr);
    assert_eq!(card.state, RunQueueState::Person, "{:?}", queue.steps(pr));
    assert_eq!(keys(&card), [key]);
    assert_eq!(card.holds[0].text, text);
}

fn passes_until_its_tested(queue: &Queue, pr: u64) {
    for _ in 0..4 {
        queue.later(MINUTE / 2);
        queue.try_pass().unwrap();
        let landed = queue.rig.fake.branch_tip(REPO, "main").unwrap();
        queue.main_says(&landed, "success");
        if queue.built(pr).is_some() {
            queue.candidate_says(pr, "success");
        }
    }
}

fn a_press_that_names_it_lets_it_merge(queue: &Queue, pr: u64, key: &str) {
    let sends = sent(queue, pr).len();
    queue.press(pr, &[]);
    queue.passes(2);
    let board = queue.pass();
    assert_eq!(queue.card(&board, pr).state, RunQueueState::Person);
    assert_eq!(sent(queue, pr).len(), sends);
    queue.press(pr, &[key]);
    passes_until_its_tested(queue, pr);
    assert!(queue.landed_as(pr).is_some(), "{:?}", queue.steps(pr));
    assert_eq!(sent(queue, pr).len(), sends + 1);
}

#[test]
fn after_10_minutes_without_a_landing_merge_a_person_has_it_and_the_next_goes_on() {
    let queue = Queue::with(&[12, 13, 14]);
    queue.passes(3);
    for pr in [12, 13, 14] {
        queue.candidate_says(pr, "success");
    }
    queue.pass();
    landing_gets(&queue, 13, FakeMerge::NoAnswer);
    let mut waited = 0;
    let board = loop {
        let board = queue.try_pass().unwrap();
        if queue.words(13).contains(&"queue-held".to_owned()) {
            break board;
        }
        if waited > 0 {
            assert_eq!(said(&board), Some(WAITING_13), "after {waited} minutes");
        }
        assert!(waited < 20, "{:?}", queue.steps(13));
        queue.later(MINUTE);
        waited += 1;
    };
    assert_eq!(waited, 11);
    let text = "GitHub did not merge it onto main for 10 minutes.";
    is_held(&queue, &board, 13, "no-landing:1", text);
    passes_until_its_tested(&queue, 14);
    assert!(queue.landed_as(14).is_some(), "{:?}", queue.steps(14));
    assert_eq!(sent(&queue, 13), Vec::<String>::new());
    a_press_that_names_it_lets_it_merge(&queue, 13, "no-landing:1");
}

#[test]
fn a_landing_merge_that_conflicts_sends_it_back_for_the_conflict() {
    let queue = second();
    landing_gets(&queue, 13, FakeMerge::Conflict);
    queue.passes(3);
    let back = format!("queue-sent-back {} conflict", head(13));
    assert!(queue.steps(13).contains(&back), "{:?}", queue.steps(13));
    assert_eq!(sent(&queue, 13), Vec::<String>::new());
}

#[test]
fn a_landing_with_another_tree_builds_it_again_on_the_tip_and_that_one_merges() {
    let queue = second();
    landing_gets(&queue, 13, FakeMerge::Tree(OTHER_TREE.into()));
    let tip = queue.rig.fake.branch_tip(REPO, "main").unwrap();
    queue.passes(2);
    let (k, _, tree, on) = queue.built(13).unwrap();
    assert_eq!((k, tree.as_str(), on), (2, OTHER_TREE, tip));
    assert_eq!(sent(&queue, 13), Vec::<String>::new());
    queue.candidate_says(13, "success");
    queue.pass();
    let landed = queue.landed_as(13).unwrap();
    let shape = queue.rig.fake.commit_shape(REPO, &landed).unwrap();
    assert_eq!(shape.tree, OTHER_TREE);
}

#[test]
fn one_built_on_the_same_tip_that_differs_again_waits_for_a_person_with_both_trees() {
    let queue = second();
    landing_gets(&queue, 13, FakeMerge::Tree(OTHER_TREE.into()));
    queue.pass();
    landing_gets(&queue, 13, FakeMerge::Tree(THIRD_TREE.into()));
    let board = queue.passes(2);
    let text = format!(
        "GitHub's merge of it onto main has tree {OTHER_TREE}, and its candidate built there has tree {THIRD_TREE}."
    );
    is_held(&queue, &board, 13, "other-tree:2", &text);
    assert_eq!(sent(&queue, 13), Vec::<String>::new());
    a_press_that_names_it_lets_it_merge(&queue, 13, "other-tree:2");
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
        *told.lock().unwrap() = ledger.issue_events(REPO, issue_of(12)).unwrap();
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
    assert_eq!(queue.landed_as(12), None);
    assert_eq!(queue.card(&board, 12).state, RunQueueState::Testing);
    queue.main_says(MOVED, "success");
    let board = queue.passes(3);
    let places = [12, 13].map(|pr| queue.card(&board, pr).place);
    assert!(places[0] < places[1], "{places:?}");
    let (k, _, _, on) = queue.built(12).unwrap();
    assert_eq!((k, on.as_str()), (2, MOVED));
    assert!(!queue.words(12).contains(&"queue-held".to_owned()));
    queue.candidate_says(12, "success");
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
    passes_until_its_tested(&queue, 13);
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
    passes_until_its_tested(&queue, 13);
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
    for turns in 0..80 {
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
    for turns in 0..80 {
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

#[test]
fn a_merge_that_lands_as_tested_keeps_those_behind_and_counts_the_tip_as_green() {
    let queue = both();
    let built = queue.built(13).unwrap();
    queue.pass();
    let landed = queue.landed_as(12).unwrap();
    assert_eq!(queue.built(13), Some(built));
    let board = queue.pass();
    assert_eq!(said(&board), None);
    let shape = queue
        .rig
        .fake
        .commit_shape(REPO, &queue.landed_as(13).unwrap());
    assert_eq!(shape.unwrap().parents, [landed]);
}

#[test]
fn a_tip_whose_own_push_run_fails_is_red_and_the_next_is_built_on_it_alone() {
    let queue = Queue::with(&[12, 13, 14]);
    queue.passes(3);
    queue.candidate_says(12, "success");
    queue.passes(2);
    let landed = queue.landed_as(12).unwrap();
    let built = queue.built(13).unwrap();
    assert_eq!(queue.built(14).unwrap().3, built.1);
    queue.main_says(&landed, "failure");
    let board = queue.passes(2);
    assert_eq!(said(&board), Some("main is red: lint"));
    assert_eq!(queue.built(13), Some(built));
    assert_eq!(queue.built(14).unwrap().3, landed);
}

#[test]
fn a_merge_that_lands_on_its_own_parent_with_another_tree_stops_the_queue() {
    let queue = both();
    let built = queue.built(13);
    queue.rig.fake.before(Op::SquashMerge, |fake| {
        let other = FakeMerge::Tree(OTHER_TREE.into());
        fake.put_merge(REPO, TIP, &head(12), other);
    });
    let board = queue.pass();
    let landed = queue.landed_as(12).unwrap();
    let shape = queue.rig.fake.commit_shape(REPO, &landed).unwrap();
    assert_eq!(
        (shape.parents, shape.tree),
        (vec![TIP.into()], OTHER_TREE.into())
    );
    let text = "Stopped: #12 landed with content that was not tested.";
    assert_eq!(said(&board), Some(text));
    assert_eq!(said(&queue.passes(3)), Some(text));
    assert_eq!(sent(&queue, 13), Vec::<String>::new());
    assert_eq!(queue.built(13), built);
    assert_eq!(sent(&queue, 12).len(), 1);
}

fn a_fix_lands_on(queue: &Queue, onto: &str) -> String {
    let fake = &queue.rig.fake;
    let made = fake.quietly(|| {
        let tree = fake.commit_shape(REPO, onto).unwrap().tree;
        fake.commit_tree(REPO, &tree, onto, "a fix").unwrap()
    });
    let TreeCommit::Made { sha } = made else {
        panic!("{made:?}")
    };
    queue.main_is_at(&sha);
    queue.main_says(&sha, "success");
    sha
}

#[test]
fn a_stop_tried_again_stays_cleared_when_main_moves_and_the_coordinator_restarts() {
    let text = "Stopped: #12 landed with content that was not tested.";
    let mut cases = Vec::new();
    for pressed_first in [false, true] {
        for passes_between in [0, 1] {
            for fixes in [1, 2] {
                cases.extend([false, true].map(|e| (pressed_first, passes_between, fixes, e)));
            }
        }
    }
    for case @ (pressed_first, passes_between, fixes, ended) in cases {
        let mut queue = both();
        queue.rig.fake.before(Op::SquashMerge, |fake| {
            let other = FakeMerge::Tree(OTHER_TREE.into());
            fake.put_merge(REPO, TIP, &head(12), other);
        });
        assert_eq!(said(&queue.pass()), Some(text), "{case:?}");
        let landed = queue.landed_as(12).unwrap();
        queue.main_says(&landed, "success");
        if ended {
            queue.ends(&queue.run(12));
        }
        let press = |queue: &Queue| {
            let records = queue.rig.ledger.queue_records();
            records.ask_try_again(project_id()).unwrap();
        };
        if pressed_first {
            press(&queue);
            if passes_between > 0 {
                queue.passes(passes_between);
            }
        }
        let mut tip = landed;
        for _ in 0..fixes {
            tip = a_fix_lands_on(&queue, &tip);
        }
        if !pressed_first {
            if passes_between > 0 {
                assert_eq!(said(&queue.passes(passes_between)), Some(text), "{case:?}");
            }
            press(&queue);
        }
        assert_eq!(said(&queue.passes(2)), None, "{case:?}");
        queue.restart();
        assert_eq!(said(&queue.passes(2)), None, "{case:?}: restarted");
        assert_eq!(queue.built(13).unwrap().3, tip, "{case:?}");
    }
}

#[test]
fn a_merge_whose_tip_moved_unseen_stands_and_the_window_is_built_on_it() {
    let queue = both();
    queue.config_at(MOVED, CONFIG);
    queue.rig.fake.move_tip_before_send(REPO, "main", MOVED);
    let board = queue.pass();
    let landed = queue.landed_as(12).unwrap();
    let shape = queue.rig.fake.commit_shape(REPO, &landed).unwrap();
    assert_eq!(shape.parents, [MOVED]);
    let text = "#12 landed on a commit it was not tested on";
    assert_eq!(said(&board), Some(text));
    assert_eq!(said(&queue.passes(2)), Some(text));
    let (k, _, _, on) = queue.built(13).unwrap();
    assert_eq!((k, on), (2, landed.clone()));
    assert_eq!(sent(&queue, 12).len(), 1);
    queue.main_says(&landed, "running");
    assert_eq!(said(&queue.pass()), Some(text));
    queue.main_says(&landed, "success");
    assert_eq!(said(&queue.passes(2)), None);
    queue.candidate_says(13, "success");
    queue.pass();
    assert!(queue.landed_as(13).is_some(), "{:?}", queue.steps(13));
}

fn landed_untested_then_main_moves_on() -> (Queue, String) {
    let queue = both();
    queue.config_at(MOVED, CONFIG);
    queue.rig.fake.move_tip_before_send(REPO, "main", MOVED);
    let board = queue.pass();
    assert_eq!(said(&board), Some(LANDED_UNTESTED));
    let landed = queue.landed_as(12).unwrap();
    queue.main_is_at(PAST);
    queue.main_says(PAST, "success");
    (queue, landed)
}

#[test]
fn an_untested_landing_main_has_moved_past_is_said_until_its_own_checks_finish() {
    let (queue, landed) = landed_untested_then_main_moves_on();
    queue.main_says(&landed, "running");
    assert_eq!(said(&queue.passes(3)), Some(LANDED_UNTESTED));
    queue.main_says(&landed, "success");
    assert_eq!(said(&queue.passes(2)), None);
}

#[test]
fn an_untested_landing_main_has_moved_past_with_no_run_is_said_for_the_checks_minutes() {
    let (queue, _) = landed_untested_then_main_moves_on();
    let checks = queue.rig.config.limits.checks_minutes * MINUTE;
    assert_eq!(said(&queue.pass()), Some(LANDED_UNTESTED));
    queue.later(checks - MINUTE);
    assert_eq!(said(&queue.pass()), Some(LANDED_UNTESTED));
    queue.later(MINUTE);
    assert_eq!(said(&queue.pass()), None);
}

#[test]
fn an_untested_landing_on_a_red_tip_is_said_by_the_pass_that_made_it() {
    let queue = Queue::with(&[12]);
    queue.main_says(TIP, "failure");
    let board = queue.passes(3);
    assert_eq!(said(&board), Some("main is red: lint"));
    queue.config_at(MOVED, CONFIG);
    queue.rig.fake.move_tip_before_send(REPO, "main", MOVED);
    queue.candidate_says(12, "success");
    let board = queue.pass();
    assert!(queue.landed_as(12).is_some(), "{:?}", queue.steps(12));
    let text = "#12 landed on a commit it was not tested on";
    assert_eq!(said(&board), Some(text));
}

fn a_person_merges(queue: &Queue, pr: u64) -> String {
    let fake = &queue.rig.fake;
    let merged = fake.quietly(|| fake.squash_merge(REPO, pr, &head(pr), "by hand"));
    assert!(matches!(merged, Ok(SquashMerge::Merged { .. })));
    queue.landed_as(pr).unwrap()
}

#[test]
fn a_merge_a_person_makes_in_mid_window_builds_the_rest_again_and_blames_nobody() {
    let queue = Queue::with(&[12, 13, 14]);
    queue.passes(3);
    let before = [12, 14].map(|pr| queue.built(pr).unwrap().0);
    let landed = a_person_merges(&queue, 13);
    queue.main_says(&landed, "success");
    let board = queue.passes(4);
    for (pr, before) in [12, 14].into_iter().zip(before) {
        let (k, ..) = queue.built(pr).unwrap();
        assert!(k > before, "{:?}", queue.steps(pr));
        assert_eq!(queue.card(&board, pr).state, RunQueueState::Testing);
        let blamed = ["queue-sent-back", "queue-held", "queue-failed"];
        let words = queue.words(pr);
        assert!(!words.iter().any(|word| blamed.contains(&word.as_str())));
    }
    assert_eq!(queue.built(12).unwrap().3, landed);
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
    fn nothing_is_sent_or_built_while_github_has_not_said_what_a_send_did() {
        for made in [false, true] {
            let queue = both();
            let fake = &queue.rig.fake;
            if made {
                fake.lose(Op::SquashMerge, 1);
            } else {
                fake.fail(Op::SquashMerge, 1);
            }
            queue.try_pass().unwrap();
            let built = [12, 13].map(|pr| queue.built(pr));
            let refs = queue.refs();
            fake.fail(Op::PullToMerge, 1);
            queue.later(MINUTE / 2);
            let board = queue.try_pass().unwrap();
            assert_eq!(said(&board), Some("Waiting for GitHub to answer"));
            assert_eq!(queue.calls(Op::SquashMerge).len(), 1, "made: {made}");
            assert_eq!([12, 13].map(|pr| queue.built(pr)), built);
            assert_eq!(queue.refs(), refs);
            queue.tests_only(|| drop(queue.pass()));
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
        let queue = Queue::with(&[12, 13, 14]);
        queue.passes(3);
        queue.candidate_says(12, "success");
        queue.pass();
        let landed = queue.landed_as(12).unwrap();
        queue.main_says(&landed, "failure");
        queue.passes(2);
        assert_ne!(queue.built(13).unwrap().3, landed);
        assert_eq!(queue.built(14).unwrap().3, landed);
        queue.candidate_says(13, "success");
        queue.candidate_says(14, "success");
        queue.rig.fake.fail(Op::SquashMerge, 1);
        queue.try_pass().unwrap();
        assert_eq!(sent(&queue, 13).len(), 1);
        assert_eq!(sent(&queue, 14), Vec::<String>::new());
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
        passes_until_its_tested(&queue, 12);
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
        passes_until_its_tested(&queue, 12);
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
                number: issue,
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
