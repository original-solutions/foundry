use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use super::*;
use crate::factory::council;
use crate::factory::github::SquashMerge;
use crate::factory::github::fake::{FakeMerge, Stopped};

const EVENTS: u32 = 60;
const CALM_ROUNDS: u32 = 40;
const OPEN_AT_ONCE: usize = 5;
const LAST_ATTEMPT: u32 = 5;
const FIRST: u64 = 12;

const WRITES: [Op; 9] = [
    Op::MergeIntoQueueRef,
    Op::CreateQueueRef,
    Op::DeleteQueueRef,
    Op::CommitTree,
    Op::BranchTip,
    Op::PullToMerge,
    Op::CommitShape,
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
    tested: bool,
    sends: usize,
    said: bool,
    read: bool,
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
    results: BTreeMap<String, &'static str>,
    passed: BTreeSet<String>,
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
            results: BTreeMap::new(),
            passed: BTreeSet::new(),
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
        if let Some(below) = open.last()
            && self.random.percent(50)
        {
            let fake = &self.queue.rig.fake;
            fake.stack_reverting_part(REPO, &self.queue.head(pr), &self.queue.head(*below));
            self.seen.insert("a stacked branch");
        }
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
        let op = WRITES[self.random.below(WRITES.len())];
        let fake = &self.queue.rig.fake;
        match self.random.below(6) {
            0 => fake.fail(op, 1),
            1 => fake.lose(op, 1),
            2 => fake.stop_before(op),
            3 => fake.stop_after(op),
            4 => fake.lose(Op::SquashMerge, 1),
            _ => {
                let silences = 1 + self.random.below(14);
                fake.fail(Op::MergeIntoQueueRef, silences);
            }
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

    fn lands_otherwise(&mut self) {
        let Some(pr) = self.any_open() else { return };
        let Some((k, ..)) = self.queue.built(pr) else {
            return;
        };
        let tree = self.fresh();
        let onto = match self.random.percent(70) {
            true => candidate::landing_branch(pr, k),
            false => "main".to_owned(),
        };
        let fake = &self.queue.rig.fake;
        fake.put_merge(REPO, &onto, &self.queue.head(pr), FakeMerge::Tree(tree));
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
        let records = self.queue.rig.ledger.queue_records();
        records.ask_try_again(project_id()).unwrap();
    }

    fn checks_go_on(&mut self, chance: usize) {
        for pr in self.open() {
            let Some((k, commit, ..)) = self.queue.built(pr) else {
                continue;
            };
            if self.results.contains_key(&commit) || !self.random.percent(chance) {
                continue;
            }
            let good = self.calm || self.random.percent(70);
            let says = if good { "success" } else { "failure" };
            let branch = candidate::branch(pr, k);
            self.queue.run_said(&commit, &branch, says);
            if good {
                self.passed.insert(commit.clone());
            }
            self.results.insert(commit, says);
        }
        let tip = self.queue.rig.fake.branch_tip(REPO, "main").unwrap();
        let mut landed = self.landed.values();
        if landed.any(|landed| landed.commit == tip && !landed.read) {
            return;
        }
        let known = self.results.get(&tip);
        let again = self.calm && known == Some(&"failure");
        if (known.is_none() || again) && self.random.percent(chance) {
            let good = self.calm || self.random.percent(85);
            let says = if good { "success" } else { "failure" };
            self.queue.main_says(&tip, says);
            self.results.insert(tip, says);
        }
    }

    fn event(&mut self) {
        match self.random.below(100) {
            0..=17 => self.opens(),
            18..=24 => self.mends(),
            25..=27 => self.person_merges(),
            28..=29 => {
                let tip = self.fresh();
                self.queue.main_is_at(&tip);
            }
            30..=39 => self.github_stumbles(),
            40..=45 => self.main_moves_at_a_send(),
            46..=49 => self.lands_otherwise(),
            50..=55 => self.presses(),
            56..=59 => {
                let minutes = self.random.below(20) as u64;
                self.queue.later(minutes * MINUTE);
            }
            _ => self.checks_go_on(80),
        }
    }

    fn pass(&mut self) {
        self.queue.later(MINUTE);
        let begun = self.queue.calls(Op::SquashMerge).len();
        let passed = catch_unwind(AssertUnwindSafe(|| self.queue.try_pass()));
        let answered = matches!(passed, Ok(Ok(_)));
        match passed {
            Ok(Ok(board)) => self.board = board,
            Ok(Err(error)) => assert!(!self.calm, "{error:?}"),
            Err(told) if told.is::<Stopped>() => {
                self.queue.restart();
                self.seen.insert("a stop");
            }
            Err(told) => resume_unwind(told),
        }
        self.judges_what_landed(begun);
        for (pr, landed) in &mut self.landed {
            let untested = format!("#{pr} landed on a commit it was not tested on");
            let other = format!("Stopped: #{pr} landed with content that was not tested.");
            let line = self.board.line.as_ref();
            let line = line.and_then(|line| line.line.as_deref());
            landed.said |= line == Some(&untested) || line == Some(&other);
            let steps = self.queue.steps(*pr);
            landed.read |= answered && steps.iter().any(|step| step.starts_with("merge-recorded"));
        }
        self.runs_end();
    }

    fn sends(&self, pr: u64) -> usize {
        let sent = format!("{pr} ");
        let calls = self.queue.calls(Op::SquashMerge);
        calls.iter().filter(|line| line.starts_with(&sent)).count()
    }

    fn tree(&self, commit: &str) -> String {
        let fake = &self.queue.rig.fake;
        fake.quietly(|| fake.commit_shape(REPO, commit).unwrap().tree)
    }

    fn content(&self, commit: &str) -> (String, String) {
        let fake = &self.queue.rig.fake;
        let shape = fake.quietly(|| fake.commit_shape(REPO, commit).unwrap());
        assert_eq!(shape.parents.len(), 1, "{commit}");
        (self.tree(&shape.parents[0]), shape.tree)
    }

    fn passed_as(&self, landed: &str) -> bool {
        let landed = self.content(landed);
        self.passed
            .iter()
            .any(|commit| self.content(commit) == landed)
    }

    fn judges_what_landed(&mut self, begun: usize) {
        for pr in self.open() {
            let Some(commit) = self.queue.landed_as(pr) else {
                continue;
            };
            assert!(self.queue.calls(Op::SquashMerge).len() > begun);
            let sends = self.sends(pr);
            self.landed.insert(
                pr,
                Landed {
                    tested: self.passed_as(&commit),
                    commit,
                    sends,
                    said: false,
                    read: false,
                },
            );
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
        let fake = &self.queue.rig.fake;
        fake.forget_faults();
        fake.forget_merges(REPO);
        self.results.retain(|_, says| *says == "success");
        for _ in 0..CALM_ROUNDS {
            self.mends();
            self.checks_go_on(100);
            self.presses();
            self.pass();
        }
    }

    fn every_merge_was_tested_or_said(&mut self) {
        for (pr, landed) in &self.landed {
            let steps = self.queue.rig.steps(&self.queue.run(*pr));
            assert!(
                landed.tested || landed.said,
                "#{pr} landed untested: {steps:#?}"
            );
            self.seen.insert(match landed.tested {
                true => "a merge that was tested",
                false => "a merge the board says was not tested",
            });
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
        for pr in self.open() {
            let steps = self.queue.steps(pr);
            let last = self.queue.run(pr).attempt() == LAST_ATTEMPT;
            assert!(last, "#{pr} is left behind: {steps:#?} {:#?}", self.board);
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
        history.every_merge_was_tested_or_said();
        history.nothing_is_left();
        seen.append(&mut history.seen);
    }
    assert_eq!(
        seen.into_iter().collect::<Vec<_>>(),
        [
            "a mended pull request",
            "a merge by hand",
            "a merge by the queue",
            "a merge that was tested",
            "a merge the board says was not tested",
            "a refused send",
            "a stacked branch",
            "a stop",
        ],
    );
}

mod every_squash_commit_has_a_tree_that_passed_on_its_parent_or_the_board_says_it_did_not {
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
