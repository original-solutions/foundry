use std::collections::BTreeSet;

use foundry_proto::factory::QueueLine;

use super::*;
use crate::factory::github::fake::FakeMerge;
use crate::factory::runs::testing::HeldFor;

const WRITES: [Op; 4] = [
    Op::CreateQueueRef,
    Op::MergeIntoQueueRef,
    Op::CommitTree,
    Op::DeleteQueueRef,
];

const UNANSWERED: &str = "GitHub gave no answer";

const TOLD: [&str; 9] = [
    "queue-joined",
    "queue-built",
    "queue-result",
    "queue-unbuilt",
    "queue-stepped-out",
    "queue-sent-back",
    "queue-held",
    "queue-left",
    "resolve-conflicts-asked",
];

struct Scene {
    pulls: &'static [u64],
    opens: fn() -> Queue,
    before_each_pass: fn(&Queue),
    checks: fn(u64) -> Option<&'static str>,
    then: &'static [fn(&Queue)],
}

struct Story {
    scene: &'static Scene,
    queue: Queue,
    begun: usize,
    said: BTreeSet<String>,
    tips: BTreeSet<String>,
    stops: usize,
}

#[derive(Debug, PartialEq)]
struct Ending {
    steps: BTreeMap<u64, Vec<String>>,
    cards: BTreeMap<u64, RunQueue>,
    branches: Vec<String>,
    line: Option<QueueLine>,
}

fn with_both() -> Queue {
    Queue::with(&[12, 13])
}

fn all_pass(_: u64) -> Option<&'static str> {
    Some("success")
}

fn only_the_first_passes(pr: u64) -> Option<&'static str> {
    Some(if pr == 12 { "success" } else { "failure" })
}

fn the_first_lands(queue: &Queue) {
    let landed = queue.merges_at_its_candidate(12);
    queue.main_says(&landed, "success");
    queue.ends(&run_of(12, 1));
}

fn merged_onto_the_tip(queue: &Queue, merge: FakeMerge) {
    queue.rig.fake.put_merge(REPO, TIP, &head(12), merge);
}

fn tree_of_the_tip(queue: &Queue) -> String {
    queue.rig.tracker.commit_shape(REPO, TIP).unwrap().tree
}

fn kind_of(step: &str) -> String {
    let words: Vec<_> = step.split(' ').collect();
    let kind = match words[0] {
        "queue-joined" | "queue-sent-back" => words.get(2),
        "queue-result" | "queue-unbuilt" | "queue-stepped-out" | "queue-held" => words.get(3),
        _ => None,
    };
    kind.map_or(words[0].to_owned(), |kind| format!("{} {kind}", words[0]))
}

static THE_FIRST_LANDS_AND_THE_SECOND_FAILS: Scene = Scene {
    pulls: &[12, 13],
    opens: with_both,
    before_each_pass: |_| {},
    checks: only_the_first_passes,
    then: &[the_first_lands],
};

static ONE_CONFLICTS_WITH_MAIN: Scene = Scene {
    pulls: &[12, 13],
    opens: || {
        let queue = with_both();
        merged_onto_the_tip(&queue, FakeMerge::Conflict);
        queue
    },
    before_each_pass: |_| {},
    checks: all_pass,
    then: &[],
};

static ONE_ADDS_NOTHING_THEN_IS_PRESSED: Scene = Scene {
    pulls: &[12, 13],
    opens: || {
        let queue = with_both();
        let tree = tree_of_the_tip(&queue);
        merged_onto_the_tip(&queue, FakeMerge::Tree(tree));
        queue
    },
    before_each_pass: |_| {},
    checks: all_pass,
    then: &[|queue| {
        merged_onto_the_tip(queue, FakeMerge::Tree("d".repeat(40)));
        let steps = queue.steps(12);
        let held = steps.iter().find(|step| step.starts_with("queue-held"));
        let k = held.unwrap().split(' ').nth(2).unwrap();
        queue.press(12, &[&format!("nothing-to-merge:{k}")]);
    }],
};

static GITHUB_REFUSES_TO_BUILD_ONE: Scene = Scene {
    pulls: &[12, 13],
    opens: with_both,
    before_each_pass: |queue| {
        if !queue.words(12).contains(&"queue-unbuilt".to_owned()) {
            let words = "Resource not accessible by integration";
            queue.rig.fake.refuse_queue_ref(REPO, words);
        }
    },
    checks: all_pass,
    then: &[],
};

static ONE_CONFLICTS_WITH_THE_ONE_AHEAD: Scene = Scene {
    pulls: &[12, 13],
    opens: with_both,
    before_each_pass: |queue| {
        if let Some((_, ahead, ..)) = queue.built(12) {
            let fake = &queue.rig.fake;
            fake.put_merge(REPO, &ahead, &head(13), FakeMerge::Conflict);
        }
    },
    checks: all_pass,
    then: &[|queue| queue.head_says(12, CheckState::Pending)],
};

static ONE_FAILS_AFTER_TWO_SEND_BACKS: Scene = Scene {
    pulls: &[12],
    opens: || {
        let queue = holds::sent_back_in_two_runs();
        queue.next_run(12);
        queue.press(12, &["sent-back-twice:4"]);
        queue
    },
    before_each_pass: |_| {},
    checks: |_| Some("failure"),
    then: &[],
};

static ONE_IS_TAKEN_OUT: Scene = Scene {
    pulls: &[12, 13],
    opens: with_both,
    before_each_pass: |_| {},
    checks: all_pass,
    then: &[|queue| {
        let tracker = &queue.rig.tracker;
        tracker.set_pull_label(REPO, 12, OUT_LABEL, true).unwrap();
    }],
};

static THE_TIP_IS_RED: Scene = Scene {
    pulls: &[12, 13],
    opens: || {
        let queue = with_both();
        queue.main_is_at(MOVED);
        queue.main_says(MOVED, "failure");
        queue
    },
    before_each_pass: |_| {},
    checks: |_| Some("failure"),
    then: &[],
};

static A_CHECK_NEVER_RUNS: Scene = Scene {
    pulls: &[12],
    opens: || Queue::with(&[12]),
    before_each_pass: |queue| queue.later(queue.rig.config.limits.checks_minutes * MINUTE),
    checks: |_| None,
    then: &[],
};

static GITHUB_NEVER_ANSWERS_A_LANDING: Scene = Scene {
    pulls: &[12, 13],
    opens: with_both,
    before_each_pass: |queue| queue.later(4 * MINUTE),
    checks: only_the_first_passes,
    then: &[|queue| {
        the_first_lands(queue);
        let landed = queue.rig.tracker.branch_tip(REPO, "main").unwrap();
        let fake = &queue.rig.fake;
        fake.put_merge(REPO, &landed, &head(13), FakeMerge::NoAnswer);
    }],
};

static SCENES: [&Scene; 10] = [
    &THE_FIRST_LANDS_AND_THE_SECOND_FAILS,
    &ONE_CONFLICTS_WITH_MAIN,
    &ONE_ADDS_NOTHING_THEN_IS_PRESSED,
    &GITHUB_REFUSES_TO_BUILD_ONE,
    &ONE_CONFLICTS_WITH_THE_ONE_AHEAD,
    &ONE_FAILS_AFTER_TWO_SEND_BACKS,
    &ONE_IS_TAKEN_OUT,
    &THE_TIP_IS_RED,
    &A_CHECK_NEVER_RUNS,
    &GITHUB_NEVER_ANSWERS_A_LANDING,
];

impl Scene {
    fn scripts_the_failure_of(&self, (op, call): &(Op, String), lose: bool) -> bool {
        if std::ptr::eq(self, &unanswered_build::GITHUB_DOES_NOT_ANSWER_A_BUILD) {
            return unanswered_build::scripts_the_failure_of(*op, call, lose);
        }
        lose && std::ptr::eq(self, &GITHUB_NEVER_ANSWERS_A_LANDING)
            && *op == Op::MergeIntoQueueRef
            && call.starts_with(&candidate::landing_branch(13, 2))
    }
}

impl Story {
    fn of(scene: &'static Scene) -> Self {
        let queue = (scene.opens)();
        let mut story = Self {
            scene,
            begun: queue.rig.fake.calls().len(),
            queue,
            said: BTreeSet::new(),
            tips: BTreeSet::new(),
            stops: 0,
        };
        for pr in scene.pulls {
            let made = story.made(*pr);
            story.said.extend(made.into_iter().map(|made| made.1));
        }
        story
    }

    fn told(mut self) -> (Self, Ending) {
        self.until_it_rests();
        for then in self.scene.then {
            then(&self.queue);
            self.until_it_rests();
        }
        let board = self.passes().unwrap_or_else(|| {
            self.stops += 1;
            self.queue.restart();
            self.passes().unwrap()
        });
        let pulls = self.scene.pulls;
        let ending = Ending {
            steps: pulls.iter().map(|pr| (*pr, self.lasting(*pr))).collect(),
            cards: pulls
                .iter()
                .filter_map(|pr| Some((*pr, board.runs.get(&self.queue.run(*pr))?.clone())))
                .map(|(pr, card)| (pr, with_no_build_named(card)))
                .collect(),
            branches: self.branches(),
            line: board.line,
        };
        (self, ending)
    }

    fn branches(&self) -> Vec<String> {
        let last = |branch: &str| {
            self.scene.pulls.iter().copied().find(|pr| {
                self.queue
                    .built(*pr)
                    .is_some_and(|(k, ..)| candidate::branch(*pr, k) == branch)
            })
        };
        let refs = self.queue.refs();
        refs.into_iter()
            .map(|branch| last(&branch).map_or(branch, |pr| format!("the last of {pr}")))
            .collect()
    }

    fn passes(&mut self) -> Option<Board> {
        (self.scene.before_each_pass)(&self.queue);
        let tip = self.queue.rig.tracker.branch_tip(REPO, "main").unwrap();
        self.tips.insert(tip);
        let mut passed = None;
        self.queue
            .tests_only(|| passed = self.queue.try_pass().ok());
        let board = passed?;
        let faults = self.queue.faults();
        let unscripted = faults.values().any(|fault| !fault.contains(UNANSWERED));
        (!unscripted).then_some(board)
    }

    fn lasting(&self, pr: u64) -> Vec<String> {
        let steps = self.steps(pr);
        let mut lasting: Vec<_> = steps
            .iter()
            .filter(|step| TOLD.contains(&step.split(' ').next().unwrap()))
            .map(|step| kind_of(step))
            .collect();
        lasting.dedup_by(|step, last| step == last && step == unanswered_build::ASIDE);
        lasting
    }

    fn until_it_rests(&mut self) {
        let mut quiet = 0;
        for _ in 0..60 {
            let before = self.seen();
            let stopped = self.passes().is_none();
            if stopped {
                self.stops += 1;
                self.queue.restart();
            }
            self.checks_run();
            quiet = match !stopped && self.seen() == before {
                true => quiet + 1,
                false => 0,
            };
            if quiet == 3 {
                return;
            }
        }
        panic!("{:?} {:?}", self.seen(), self.queue.faults());
    }

    fn seen(&self) -> (Vec<Vec<String>>, usize, Vec<u64>) {
        let steps = self.scene.pulls.iter().map(|pr| self.steps(*pr));
        let reads = self.queue.rig.reads.lock().unwrap();
        let waited = reads.queue.landings.values().map(|asked| asked.waited_ms);
        (steps.collect(), self.said.len(), waited.collect())
    }

    fn runs(&self, pr: u64) -> impl Iterator<Item = RunId> {
        (1..=self.queue.run(pr).attempt()).map(move |attempt| run_of(pr, attempt))
    }

    fn steps(&self, pr: u64) -> Vec<String> {
        self.runs(pr)
            .flat_map(|run| self.queue.rig.steps(&run))
            .collect()
    }

    fn checks_run(&mut self) {
        for pr in self.scene.pulls {
            let Some(conclusion) = (self.scene.checks)(*pr) else {
                continue;
            };
            for (k, commit, _) in self.made(*pr) {
                if self.said.insert(commit.clone()) {
                    let branch = candidate::branch(*pr, k);
                    self.queue.run_said(&commit, &branch, conclusion);
                }
            }
        }
    }

    fn made(&self, pr: u64) -> Vec<(u32, String, String)> {
        self.runs(pr)
            .flat_map(|run| self.queue.rig.events(&run))
            .filter_map(|event| Step::of(&event))
            .filter_map(|step| match step {
                Step::QueueBuilt { k, commit, on, .. } => Some((k, commit, on)),
                _ => None,
            })
            .collect()
    }

    fn uses_only_what_was_built(&self, at: &str) {
        let known: BTreeSet<String> = self
            .scene
            .pulls
            .iter()
            .flat_map(|pr| self.made(*pr))
            .map(|(_, commit, _)| commit)
            .collect();
        for pr in self.scene.pulls.iter().copied() {
            for (_, _, on) in self.made(pr) {
                assert!(
                    on == TIP || self.tips.contains(&on) || known.contains(&on),
                    "{at}: {:?}",
                    self.steps(pr)
                );
            }
            let mut built = BTreeSet::new();
            let mut building = BTreeSet::new();
            for step in self.steps(pr) {
                let words: Vec<_> = step.split(' ').collect();
                match words[0] {
                    "queue-building" => {
                        assert!(building.insert(words[2].to_owned()), "{at}: {step}");
                    }
                    "queue-built" => {
                        built.insert(words[2].to_owned());
                    }
                    "queue-result" => assert!(built.contains(words[2]), "{at}: {step}"),
                    _ => {}
                }
            }
        }
        let made: Vec<_> = self
            .queue
            .calls(Op::CreateQueueRef)
            .into_iter()
            .map(|call| call.split(' ').next().unwrap().to_owned())
            .filter(|branch| branch.starts_with("foundry-queue/"))
            .collect();
        let once: BTreeSet<_> = made.iter().collect();
        assert_eq!(once.len(), made.len(), "{at}: {made:?}");
    }
}

fn with_no_build_named(mut card: RunQueue) -> RunQueue {
    for hold in &mut card.holds {
        if let Some((kind, _)) = hold.key.split_once(':') {
            hold.key = kind.to_owned();
        }
    }
    card
}

fn the_scene_ends_the_same_wherever_it_stops(scene: &'static Scene) {
    const LANES: usize = 8;
    let (clean, whole) = Story::of(scene).told();
    let whole = &whole;
    assert_eq!(clean.stops, 0);
    clean.uses_only_what_was_built("no stop");
    let steps: usize = whole.steps.values().map(Vec::len).sum();
    let stops_in = |lane: usize| {
        let mut stopped = 0;
        for held in (lane..).step_by(LANES) {
            let mut story = Story::of(scene);
            story.queue.rig.guard = Box::new(HeldFor::new(held));
            let (story, ending) = story.told();
            story.uses_only_what_was_built(&format!("check {held}"));
            assert_eq!(&ending, whole, "check {held}");
            match story.stops {
                0 => break,
                stops => stopped += stops,
            }
        }
        stopped
    };
    let stopped: usize = std::thread::scope(|scope| {
        let lanes: Vec<_> = (1..=LANES)
            .map(|lane| scope.spawn(move || stops_in(lane)))
            .collect();
        lanes.into_iter().map(|lane| lane.join().unwrap()).sum()
    });
    assert!(stopped > steps, "{stopped} stops for {steps} steps");
    let calls = clean.queue.rig.fake.calls();
    let writes: Vec<_> = (clean.begun..calls.len())
        .filter(|index| WRITES.contains(&calls[*index].0))
        .collect();
    assert!(!writes.is_empty());
    for index in writes {
        for lose in [false, true] {
            let story = Story::of(scene);
            story.queue.rig.fake.fail_at(index, lose);
            let (story, ending) = story.told();
            let at = format!("call {index} {:?} lost {lose}", calls[index]);
            let scripted = scene.scripts_the_failure_of(&calls[index], lose);
            assert_eq!(story.stops, usize::from(!scripted), "{at}");
            story.uses_only_what_was_built(&at);
            assert_eq!(&ending, whole, "{at}");
        }
    }
}

#[test]
fn a_story_with_no_stop_sends_the_second_back_and_leaves_no_branch() {
    let (story, ending) = Story::of(&THE_FIRST_LANDS_AND_THE_SECOND_FAILS).told();
    assert_eq!(story.stops, 0);
    assert_eq!(
        ending.steps[&12],
        ["queue-joined itself", "queue-built", "queue-result passed"]
    );
    let last = &ending.steps[&13][5..];
    let sent_back = [
        "queue-stepped-out failed",
        "queue-sent-back checks",
        "resolve-conflicts-asked",
    ];
    assert_eq!(last, sent_back);
    assert_eq!(ending.branches, Vec::<String>::new());
    assert_eq!(ending.cards[&13].state, RunQueueState::Out);
}

#[test]
fn the_stories_reach_every_step_the_queue_writes_and_every_reason_it_gives() {
    let reached: BTreeSet<String> = SCENES
        .into_iter()
        .flat_map(|scene| Story::of(scene).told().1.steps.into_values().flatten())
        .collect();
    let written = [
        "queue-built",
        "queue-held build-refused",
        "queue-held no-landing",
        "queue-held nothing-to-merge",
        "queue-held sent-back-twice",
        "queue-joined itself",
        "queue-joined press",
        "queue-left",
        "queue-result failed",
        "queue-result no-result",
        "queue-result passed",
        "queue-sent-back checks",
        "queue-sent-back conflict",
        "queue-stepped-out beside",
        "queue-stepped-out failed",
        "queue-stepped-out tip-red",
        "queue-unbuilt conflict",
        "queue-unbuilt nothing",
        "queue-unbuilt refused",
        "resolve-conflicts-asked",
    ];
    assert_eq!(reached, written.map(str::to_owned).into());
}

#[test]
fn a_restart_at_any_step_of_a_merge_and_a_send_back_ends_the_same() {
    the_scene_ends_the_same_wherever_it_stops(&THE_FIRST_LANDS_AND_THE_SECOND_FAILS);
}

#[test]
fn a_restart_at_any_step_of_a_conflict_with_main_ends_the_same() {
    the_scene_ends_the_same_wherever_it_stops(&ONE_CONFLICTS_WITH_MAIN);
}

#[test]
fn a_restart_at_any_step_of_one_with_nothing_to_merge_ends_the_same() {
    the_scene_ends_the_same_wherever_it_stops(&ONE_ADDS_NOTHING_THEN_IS_PRESSED);
}

#[test]
fn a_restart_at_any_step_of_a_refused_build_ends_the_same() {
    the_scene_ends_the_same_wherever_it_stops(&GITHUB_REFUSES_TO_BUILD_ONE);
}

#[test]
fn a_restart_at_any_step_of_a_conflict_with_the_one_ahead_ends_the_same() {
    the_scene_ends_the_same_wherever_it_stops(&ONE_CONFLICTS_WITH_THE_ONE_AHEAD);
}

#[test]
fn a_restart_at_any_step_of_a_third_failure_ends_the_same() {
    the_scene_ends_the_same_wherever_it_stops(&ONE_FAILS_AFTER_TWO_SEND_BACKS);
}

#[test]
fn a_restart_at_any_step_of_taking_one_out_ends_the_same() {
    the_scene_ends_the_same_wherever_it_stops(&ONE_IS_TAKEN_OUT);
}

#[test]
fn a_restart_at_any_step_while_the_tip_is_red_ends_the_same() {
    the_scene_ends_the_same_wherever_it_stops(&THE_TIP_IS_RED);
}

#[test]
fn a_restart_at_any_step_of_a_check_that_never_runs_ends_the_same() {
    the_scene_ends_the_same_wherever_it_stops(&A_CHECK_NEVER_RUNS);
}

#[test]
fn a_restart_at_any_step_of_a_landing_never_answered_ends_the_same() {
    the_scene_ends_the_same_wherever_it_stops(&GITHUB_NEVER_ANSWERS_A_LANDING);
}

mod unanswered_build {
    use super::*;

    pub(super) static GITHUB_DOES_NOT_ANSWER_A_BUILD: Scene = Scene {
        pulls: &[12, 13],
        opens: with_both,
        before_each_pass: |queue| {
            queue.later(5 * MINUTE);
            let aside = queue.words(12).contains(&"queue-stepped-out".to_owned());
            let tree = FakeMerge::Tree("c".repeat(40));
            merged_onto_the_tip(queue, if aside { tree } else { FakeMerge::NoAnswer });
        },
        checks: all_pass,
        then: &[],
    };

    pub(super) const ASIDE: &str = "queue-stepped-out unanswered";
    const TRIES: u32 = 6;

    pub(super) fn scripts_the_failure_of(op: Op, call: &str, lose: bool) -> bool {
        let names = |k| {
            [candidate::build_branch(12, k), candidate::branch(12, k)]
                .iter()
                .any(|branch| call.split(' ').any(|word| word == branch))
        };
        match op {
            Op::DeleteQueueRef => names(TRIES + 1),
            _ if names(TRIES) || names(TRIES + 1) => true,
            Op::MergeIntoQueueRef => lose && (1..TRIES).any(names),
            _ => false,
        }
    }

    #[test]
    fn it_steps_aside_once_and_is_built_when_github_answers() {
        let (story, ending) = Story::of(&GITHUB_DOES_NOT_ANSWER_A_BUILD).told();
        assert_eq!(story.stops, 0);
        assert_eq!(
            ending.steps[&12],
            [
                "queue-joined itself",
                ASIDE,
                "queue-built",
                "queue-result passed"
            ]
        );
        assert_eq!(story.queue.built(12).unwrap().0, TRIES + 1);
    }

    #[test]
    fn a_restart_at_any_step_of_it_ends_the_same() {
        the_scene_ends_the_same_wherever_it_stops(&GITHUB_DOES_NOT_ANSWER_A_BUILD);
    }
}
