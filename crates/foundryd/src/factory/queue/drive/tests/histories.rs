use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use super::direct::github_says;
use super::*;
use crate::factory::council;
use crate::factory::github::SquashMerge;
use crate::factory::github::fake::{FakeMerge, Stopped};
use crate::factory::github::read::Mergeable;

const EVENTS: u32 = 60;
const CALM_ROUNDS: u32 = 40;
const OPEN_AT_ONCE: usize = 5;
const LAST_ATTEMPT: u32 = 5;
const FIRST: u64 = 12;

const ASKED: [Op; 6] = [
    Op::BranchTip,
    Op::RefChecks,
    Op::PullToMerge,
    Op::HasPullLabel,
    Op::SquashMerge,
    Op::CouncilPost,
];

struct Printed(u64);

impl Drop for Printed {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("the history of seed {} failed", self.0);
        }
    }
}

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    fn below(&mut self, limit: usize) -> usize {
        usize::try_from(self.next() % limit as u64).unwrap()
    }

    fn percent(&mut self, chance: usize) -> bool {
        self.below(100) < chance
    }
}

struct Landed {
    commit: String,
    sends: usize,
}

struct History {
    random: Random,
    queue: Queue,
    calm: bool,
    board: Board,
    pulls: Vec<u64>,
    by_hand: BTreeSet<u64>,
    ended: BTreeSet<u64>,
    landed: BTreeMap<u64, Landed>,
    made: u64,
    seen: BTreeSet<&'static str>,
}

impl History {
    fn new(seed: u64) -> Self {
        Self {
            random: Random(seed),
            queue: Queue::new(),
            calm: false,
            board: Board::default(),
            pulls: Vec::new(),
            by_hand: BTreeSet::new(),
            ended: BTreeSet::new(),
            landed: BTreeMap::new(),
            made: 0,
            seen: BTreeSet::new(),
        }
    }

    fn fresh(&mut self) -> String {
        self.made += 1;
        format!("{:e<40}", format!("{}f", self.made))
    }

    fn open(&self) -> Vec<u64> {
        let mut open = self.pulls.clone();
        open.retain(|pr| !self.by_hand.contains(pr) && !self.landed.contains_key(pr));
        open
    }

    fn any_open(&mut self) -> Option<u64> {
        let open = self.open();
        (!open.is_empty()).then(|| open[self.random.below(open.len())])
    }

    fn opens(&mut self) {
        let open = self.open();
        if open.len() >= OPEN_AT_ONCE {
            return;
        }
        let pr = FIRST + self.pulls.len() as u64;
        self.queue.ready(pr);
        self.pulls.push(pr);
    }

    fn mends(&mut self) {
        for pr in self.open() {
            let words = self.queue.words(pr);
            let back = words.iter().any(|word| word == "queue-sent-back");
            if back && self.queue.run(pr).attempt() < LAST_ATTEMPT {
                let head = self.fresh();
                self.queue.next_run_at(pr, &head);
                self.seen.insert("a mended pull request");
            }
        }
    }

    fn person_merges(&mut self) {
        let Some(pr) = self.any_open() else { return };
        let queue = &self.queue;
        let head = queue.head(pr);
        let merged = queue
            .rig
            .fake
            .quietly(|| queue.rig.fake.squash_merge(REPO, pr, &head, "by hand"));
        let Ok(SquashMerge::Merged { sha }) = merged else {
            return;
        };
        queue.config_at(&sha, CONFIG);
        self.by_hand.insert(pr);
        self.seen.insert("a merge by hand");
    }

    fn github_stumbles(&mut self) {
        let op = ASKED[self.random.below(ASKED.len())];
        let fake = &self.queue.rig.fake;
        match self.random.below(6) {
            0 => fake.fail(op, 1),
            1 => fake.lose(op, 1),
            2 => fake.stop_before(op),
            3 => fake.stop_after(op),
            4 => fake.lose(Op::SquashMerge, 1),
            _ => fake.stop_after(Op::SquashMerge),
        }
    }

    fn main_moves_at_a_send(&mut self) {
        let tip = self.fresh();
        self.queue.config_at(&tip, CONFIG);
        let fake = &self.queue.rig.fake;
        if self.random.percent(50) {
            fake.move_tip_before_send(REPO, "main", &tip);
        } else {
            fake.move_tip_during_send(REPO, "main", &tip);
        }
    }

    fn presses(&mut self) {
        for pr in self.open() {
            let run = self.queue.run(pr);
            let Some(card) = self.board.runs.get(&run) else {
                continue;
            };
            if card.state == RunQueueState::Person {
                let keys = keys(card);
                self.queue.press(pr, &keys);
            }
        }
    }

    fn conflicts(&mut self) {
        let Some(pr) = self.any_open() else { return };
        if self.queue.run(pr).attempt() < LAST_ATTEMPT {
            let head = self.queue.head(pr);
            let fake = &self.queue.rig.fake;
            fake.put_merge(REPO, "main", &head, FakeMerge::Conflict);
            self.seen.insert("a conflict");
        }
    }

    fn github_works_it_out(&mut self) {
        let Some(pr) = self.any_open() else { return };
        let said = match self.random.percent(50) {
            true => Mergeable::Unknown,
            false => Mergeable::Mergeable,
        };
        github_says(&self.queue, pr, said);
    }

    fn main_is_checked(&mut self) {
        let tip = self.queue.rig.fake.branch_tip(REPO, "main").unwrap();
        let says = match self.random.percent(50) {
            true => "success",
            false => "failure",
        };
        self.queue.main_says(&tip, says);
    }

    fn event(&mut self) {
        match self.random.below(100) {
            0..=24 => self.opens(),
            25..=34 => self.mends(),
            35..=37 => self.person_merges(),
            38..=39 => {
                let tip = self.fresh();
                self.queue.main_is_at(&tip);
            }
            40..=54 => self.github_stumbles(),
            55..=64 => self.main_moves_at_a_send(),
            65..=74 => self.conflicts(),
            75..=84 => self.github_works_it_out(),
            85..=89 => self.presses(),
            90..=94 => {
                let minutes = self.random.below(20) as u64;
                self.queue.later(minutes * MINUTE);
            }
            _ => self.main_is_checked(),
        }
    }

    fn pass(&mut self) {
        self.queue.later(MINUTE);
        let passed = catch_unwind(AssertUnwindSafe(|| self.queue.try_pass()));
        match passed {
            Ok(Ok(board)) => self.board = board,
            Ok(Err(error)) => assert!(!self.calm, "{error:?}"),
            Err(told) if told.is::<Stopped>() => {
                self.queue.restart();
                self.seen.insert("a stop");
            }
            Err(told) => resume_unwind(told),
        }
        assert_eq!(self.queue.refs(), Vec::<String>::new());
        self.sees_what_landed();
        self.runs_end();
    }

    fn sends(&self, pr: u64) -> usize {
        let sent = format!("{pr} ");
        let calls = self.queue.calls(Op::SquashMerge);
        calls.iter().filter(|line| line.starts_with(&sent)).count()
    }

    fn sees_what_landed(&mut self) {
        for pr in self.open() {
            let Some(commit) = self.queue.landed_as(pr) else {
                continue;
            };
            let sent = self.queue.calls(Op::SquashMerge);
            let to = format!("{pr} ");
            let last = sent.iter().rfind(|line| line.starts_with(&to)).unwrap();
            assert!(last.contains(&self.queue.head(pr)), "#{pr}: {last}");
            let sends = self.sends(pr);
            self.landed.insert(pr, Landed { commit, sends });
            self.seen.insert("a merge by the queue");
        }
    }

    fn runs_end(&mut self) {
        let done: Vec<u64> = self
            .by_hand
            .iter()
            .chain(self.landed.keys())
            .copied()
            .collect();
        for pr in done {
            let run = self.queue.run(pr);
            let told = self.by_hand.contains(&pr)
                || self
                    .queue
                    .rig
                    .steps(&run)
                    .iter()
                    .any(|step| step.starts_with("merge-commented"));
            if told && !self.ended.contains(&pr) && self.random.percent(30) {
                self.queue.ends(&run);
                self.ended.insert(pr);
            }
        }
    }

    fn settles(&mut self) {
        self.calm = true;
        self.queue.rig.fake.forget_faults();
        for pr in self.open() {
            github_says(&self.queue, pr, Mergeable::Mergeable);
        }
        for _ in 0..CALM_ROUNDS {
            self.mends();
            self.presses();
            self.pass();
        }
    }

    fn every_merge_was_sent_once_and_said_once(&mut self) {
        for (pr, landed) in &self.landed {
            let steps = self.queue.rig.steps(&self.queue.run(*pr));
            if steps.iter().any(|step| step.starts_with("queue-refused")) {
                self.seen.insert("a refused send");
            }
            assert_eq!(self.sends(*pr), landed.sends, "#{pr} was sent again");
            let comments = self.queue.rig.fake.comments_on(REPO, *pr);
            let told = council::merged_text(&landed.commit);
            let told = comments.iter().filter(|kept| kept.body.contains(&told));
            assert_eq!(told.count(), 1, "#{pr}: {comments:#?}");
        }
    }

    fn nothing_is_left(&self) {
        if let Some(pr) = self.open().into_iter().next() {
            let steps = self.queue.steps(pr);
            panic!("#{pr} is left behind: {steps:#?} {:#?}", self.board);
        }
    }
}

fn lived(seeds: std::ops::Range<u64>) {
    let mut seen = BTreeSet::new();
    for seed in seeds {
        let _printed = Printed(seed);
        let mut history = History::new(seed);
        for _ in 0..EVENTS {
            history.event();
            history.pass();
        }
        history.settles();
        history.every_merge_was_sent_once_and_said_once();
        history.nothing_is_left();
        seen.append(&mut history.seen);
    }
    assert_eq!(
        seen.into_iter().collect::<Vec<_>>(),
        [
            "a conflict",
            "a mended pull request",
            "a merge by hand",
            "a merge by the queue",
            "a refused send",
            "a stop",
        ],
    );
}

mod every_pull_request_merges_once_at_its_gated_head_and_none_is_left_behind {
    use super::lived;

    #[test]
    fn in_histories_0_to_7() {
        lived(0..8);
    }

    #[test]
    fn in_histories_8_to_15() {
        lived(8..16);
    }

    #[test]
    fn in_histories_16_to_23() {
        lived(16..24);
    }

    #[test]
    fn in_histories_24_to_31() {
        lived(24..32);
    }
}
