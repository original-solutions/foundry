use std::collections::BTreeSet;

use super::*;
use crate::factory::runs::testing::HeldFor;

const WRITES: [Op; 4] = [
    Op::CreateQueueRef,
    Op::MergeIntoQueueRef,
    Op::CommitTree,
    Op::DeleteQueueRef,
];

struct Story {
    queue: Queue,
    said: BTreeSet<String>,
    stops: usize,
}

#[derive(Debug, PartialEq)]
struct Ending {
    first: Vec<String>,
    second: Vec<String>,
    branches: Vec<String>,
    card: RunQueue,
}

impl Story {
    fn new() -> Self {
        Self {
            queue: Queue::with(&[12, 13]),
            said: BTreeSet::new(),
            stops: 0,
        }
    }

    fn told(mut self) -> (Self, Ending) {
        self.until_it_rests();
        let landed = self.queue.merges_at_its_candidate(12);
        self.queue.main_says(&landed, "success");
        self.queue.ends(&run_of(12, 1));
        self.until_it_rests();
        let board = self.queue.try_pass().unwrap_or_else(|_| {
            self.stops += 1;
            self.queue.restart();
            self.queue.pass()
        });
        let ending = Ending {
            first: self.lasting(12),
            second: self.lasting(13),
            branches: self.queue.refs(),
            card: self.queue.card(&board, 13),
        };
        (self, ending)
    }

    fn lasting(&self, pr: u64) -> Vec<String> {
        self.queue
            .rig
            .steps(&run_of(pr, 1))
            .iter()
            .map(|step| step.split(' ').next().unwrap().to_owned())
            .filter(|step| {
                [
                    "queue-joined",
                    "queue-sent-back",
                    "queue-left",
                    "queue-held",
                    "resolve-conflicts-asked",
                ]
                .contains(&step.as_str())
            })
            .collect()
    }

    fn until_it_rests(&mut self) {
        let mut quiet = 0;
        for _ in 0..40 {
            let before = self.seen();
            let stopped = self.queue.try_pass().is_err() || !self.queue.faults().is_empty();
            if stopped {
                self.stops += 1;
                self.queue.restart();
            }
            self.checks_run();
            quiet = match !stopped && self.seen() == before {
                true => quiet + 1,
                false => 0,
            };
            if quiet == 2 {
                return;
            }
        }
        panic!("{:?} {:?}", self.steps(12), self.steps(13));
    }

    fn seen(&self) -> (Vec<String>, Vec<String>, usize) {
        (self.steps(12), self.steps(13), self.said.len())
    }

    fn steps(&self, pr: u64) -> Vec<String> {
        self.queue.rig.steps(&run_of(pr, 1))
    }

    fn checks_run(&mut self) {
        for (pr, conclusion) in [(12, "success"), (13, "failure")] {
            for (k, commit, _) in self.made(pr) {
                if self.said.insert(commit.clone()) {
                    self.queue
                        .run_said(&commit, &candidate::branch(pr, k), conclusion);
                }
            }
        }
    }

    fn made(&self, pr: u64) -> Vec<(u32, String, String)> {
        self.queue
            .rig
            .events(&run_of(pr, 1))
            .iter()
            .filter_map(Step::of)
            .filter_map(|step| match step {
                Step::QueueBuilt { k, commit, on, .. } => Some((k, commit, on)),
                _ => None,
            })
            .collect()
    }

    fn uses_only_what_was_built(&self, at: &str) {
        let known: BTreeSet<String> = [12, 13]
            .iter()
            .flat_map(|pr| self.made(*pr))
            .map(|(_, commit, _)| commit)
            .collect();
        for pr in [12, 13] {
            for (_, _, on) in self.made(pr) {
                assert!(
                    on == TIP || known.contains(&on),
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

#[test]
fn a_story_with_no_stop_sends_the_second_back_and_leaves_no_branch() {
    let (story, ending) = Story::new().told();
    assert_eq!(story.stops, 0);
    assert_eq!(ending.first, ["queue-joined"]);
    assert_eq!(
        ending.second,
        ["queue-joined", "queue-sent-back", "resolve-conflicts-asked"]
    );
    assert_eq!(ending.branches, Vec::<String>::new());
    assert_eq!(ending.card.state, RunQueueState::Out);
}

#[test]
fn a_coordinator_that_stops_between_any_two_steps_or_writes_is_followed_to_the_same_end() {
    const LANES: usize = 8;
    let (_, whole) = Story::new().told();
    let whole = &whole;
    let stops_in = |lane: usize| {
        let mut stopped = 0;
        for held in (lane..).step_by(LANES) {
            let mut story = Story::new();
            story.queue.rig.guard = Box::new(HeldFor::new(held));
            let (story, ending) = story.told();
            story.uses_only_what_was_built(&format!("check {held}"));
            assert_eq!(&ending, whole, "check {held} {:?}", story.steps(13));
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
    assert!(stopped > 40, "{stopped}");
}

#[test]
fn a_github_write_whose_answer_is_lost_at_a_stop_ends_the_same() {
    let (clean, whole) = Story::new().told();
    let writes: Vec<_> = clean
        .queue
        .rig
        .fake
        .calls()
        .iter()
        .enumerate()
        .filter(|(_, (op, _))| WRITES.contains(op))
        .map(|(index, _)| index)
        .collect();
    assert!(writes.len() > 10, "{writes:?}");
    for index in writes {
        for lose in [false, true] {
            let story = Story::new();
            story.queue.rig.fake.fail_at(index, lose);
            let (story, ending) = story.told();
            let at = format!("call {index} lost {lose}");
            assert_eq!(story.stops, 1, "{at}");
            story.uses_only_what_was_built(&at);
            assert_eq!(ending, whole, "{at} {:?}", story.steps(13));
        }
    }
}
