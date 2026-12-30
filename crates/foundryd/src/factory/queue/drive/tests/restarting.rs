use foundry_proto::factory::QueueLine;

use super::direct::{github_says, landed, that_wait};
use super::*;
use crate::factory::github::fake::{FakeMerge, SQUASHED_AS};
use crate::factory::github::read::Mergeable;
use crate::factory::runs::testing::HeldFor;

const TOLD: [&str; 6] = [
    "queue-joined",
    "queue-sent-back",
    "queue-held",
    "queue-left",
    "resolve-conflicts-asked",
    "merge-recorded",
];

struct Scene {
    pulls: &'static [u64],
    opens: fn() -> Queue,
    then: &'static [fn(&Queue)],
}

struct Story {
    scene: &'static Scene,
    queue: Queue,
    begun: usize,
    stops: usize,
}

#[derive(Debug, PartialEq)]
struct Ending {
    steps: BTreeMap<u64, Vec<String>>,
    cards: BTreeMap<u64, RunQueue>,
    branches: Vec<String>,
    line: Option<QueueLine>,
}

static ONE_CONFLICTS_AND_ITS_NEXT_HEAD_CONFLICTS_TOO: Scene = Scene {
    pulls: &[12, 13],
    opens: || {
        let queue = that_wait(&[12, 13]);
        github_says(&queue, 12, Mergeable::Conflicting);
        queue
    },
    then: &[|queue| {
        queue.next_run_at(12, &"1".repeat(40));
        github_says(queue, 12, Mergeable::Conflicting);
    }],
};

static ONE_IS_TAKEN_OUT: Scene = Scene {
    pulls: &[12, 13],
    opens: || that_wait(&[12, 13]),
    then: &[|queue| {
        let tracker = &queue.rig.tracker;
        tracker.set_pull_label(REPO, 12, OUT_LABEL, true).unwrap();
    }],
};

static THE_TIP_IS_RED: Scene = Scene {
    pulls: &[12, 13],
    opens: || {
        let queue = that_wait(&[12, 13]);
        queue.main_is_at(MOVED);
        queue.main_says(MOVED, "failure");
        queue
    },
    then: &[],
};

static AN_OLDER_BUILD_LEFT_ITS_BRANCHES: Scene = Scene {
    pulls: &[12, 13],
    opens: || {
        let queue = that_wait(&[12, 13]);
        queue.built_by_an_older_build(12, 1);
        queue.built_by_an_older_build(13, 1);
        queue
    },
    then: &[],
};

static ONE_MERGES_AND_THE_NEXT_THEN_CONFLICTS: Scene = Scene {
    pulls: &[12, 13],
    opens: || {
        let queue = Queue::with(&[12, 13]);
        let fake = &queue.rig.fake;
        fake.put_merge(REPO, SQUASHED_AS, &head(13), FakeMerge::Conflict);
        queue
    },
    then: &[],
};

impl Story {
    fn of(scene: &'static Scene) -> Self {
        let queue = (scene.opens)();
        Self {
            scene,
            begun: queue.rig.fake.calls().len(),
            queue,
            stops: 0,
        }
    }

    fn stopped_at(scene: &'static Scene, check: usize) -> Self {
        let mut story = Self::of(scene);
        story.queue.rig.guard = Box::new(HeldFor::new(check));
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
                .collect(),
            branches: self.queue.refs(),
            line: board.line,
        };
        (self, ending)
    }

    fn passes(&mut self) -> Option<Board> {
        self.queue.later(MINUTE);
        let board = self.queue.try_pass().ok()?;
        self.queue.faults().is_empty().then_some(board)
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

    fn seen(&self) -> Vec<Vec<String>> {
        let pulls = self.scene.pulls.iter();
        pulls.map(|pr| self.steps(*pr)).collect()
    }

    fn steps(&self, pr: u64) -> Vec<String> {
        (1..=self.queue.run(pr).attempt())
            .flat_map(|attempt| self.queue.rig.steps(&run_of(pr, attempt)))
            .collect()
    }

    fn lasting(&self, pr: u64) -> Vec<String> {
        self.steps(pr)
            .into_iter()
            .filter(|step| TOLD.contains(&step.split(' ').next().unwrap()))
            .collect()
    }

    fn calls_of(&self, op: Op) -> Vec<usize> {
        let calls = self.queue.rig.fake.calls();
        (self.begun..calls.len())
            .filter(|index| calls[*index].0 == op)
            .collect()
    }

    fn sent_once_at_most(&self, at: &str) {
        let sent = self.queue.calls(Op::SquashMerge);
        for pr in self.scene.pulls {
            let of_it = sent.iter().filter(|line| line.contains(&head(*pr)));
            assert!(of_it.count() <= 1, "{at}: {sent:?}");
        }
    }
}

fn the_scene_ends_the_same_wherever_it_stops(scene: &'static Scene) {
    let (clean, whole) = Story::of(scene).told();
    assert_eq!(clean.stops, 0);
    let steps: usize = whole.steps.values().map(Vec::len).sum();
    let mut stopped = 0;
    for check in 1.. {
        let (story, ending) = Story::stopped_at(scene, check).told();
        assert_eq!(ending, whole, "check {check}");
        if story.stops == 0 {
            break;
        }
        stopped += story.stops;
    }
    assert!(stopped > steps, "{stopped} stops for {steps} steps");
}

#[test]
fn a_restart_at_any_step_of_two_conflicts_ends_the_same() {
    let scene = &ONE_CONFLICTS_AND_ITS_NEXT_HEAD_CONFLICTS_TOO;
    let (_, whole) = Story::of(scene).told();
    let asked = |step: &&String| step.starts_with("resolve-conflicts-asked");
    assert_eq!(whole.steps[&12].iter().filter(asked).count(), 2);
    the_scene_ends_the_same_wherever_it_stops(scene);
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
fn a_restart_at_any_step_of_deleting_an_older_builds_branches_ends_the_same() {
    let scene = &AN_OLDER_BUILD_LEFT_ITS_BRANCHES;
    let (clean, whole) = Story::of(scene).told();
    assert_eq!(whole.branches, Vec::<String>::new());
    the_scene_ends_the_same_wherever_it_stops(scene);
    let deletes = clean.calls_of(Op::DeleteQueueRef);
    assert!(!deletes.is_empty());
    for index in deletes {
        for lose in [false, true] {
            let story = Story::of(scene);
            story.queue.rig.fake.fail_at(index, lose);
            let (story, ending) = story.told();
            assert_eq!(story.stops, 1, "call {index} lost {lose}");
            assert_eq!(ending, whole, "call {index} lost {lose}");
        }
    }
}

#[test]
fn a_restart_at_any_step_of_a_merge_sends_it_once_and_the_next_one_goes_on() {
    let scene = &ONE_MERGES_AND_THE_NEXT_THEN_CONFLICTS;
    let (clean, whole) = Story::of(scene).told();
    assert_eq!(clean.stops, 0);
    assert_eq!(landed(&clean.queue), [12]);
    let mut merged = 0;
    for check in 1.. {
        let (story, ending) = Story::stopped_at(scene, check).told();
        let at = format!("check {check}");
        story.sent_once_at_most(&at);
        if story.stops == 0 {
            break;
        }
        assert_eq!(landed(&story.queue), [12], "{at}");
        assert_eq!(ending, whole, "{at}");
        merged += 1;
    }
    assert!(merged > 0);
}
