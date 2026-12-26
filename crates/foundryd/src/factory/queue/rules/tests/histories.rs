use std::collections::{BTreeMap, BTreeSet};

use super::*;

const SEEDS: std::ops::Range<u64> = 0..600;
const EVENTS: usize = 120;
const CALM_ROUNDS: usize = 400;
const PRESSES: usize = 3;
const NAMES: [&str; 2] = ["lint", "test"];

type Tree = BTreeSet<String>;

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

#[derive(Clone, Default)]
struct Change {
    breaks: Option<&'static str>,
    breaks_with: Option<(String, &'static str)>,
    clashes: Vec<String>,
    fixes: Option<String>,
    lands_otherwise: bool,
    breaks_there: Option<&'static str>,
}

enum Joined {
    Tree(Tree),
    Conflict,
    Nothing,
}

struct World {
    random: Random,
    calm: bool,
    snapshot: Snapshot,
    changes: BTreeMap<String, Change>,
    trees: BTreeMap<String, Tree>,
    ends: BTreeMap<String, Vec<Check>>,
    flaked: BTreeSet<(u64, String)>,
    away: Vec<Pull>,
    silent: bool,
    asked: BTreeMap<(u64, u32, String), BTreeSet<u64>>,
    commits: u64,
    numbers: u64,
    seen: BTreeSet<&'static str>,
}

fn name(tree: &Tree) -> String {
    tree.iter().cloned().collect::<Vec<_>>().join("+")
}

fn each(state: CheckState) -> Vec<Check> {
    NAMES
        .iter()
        .map(|check| Check {
            name: (*check).into(),
            state,
        })
        .collect()
}

impl World {
    fn new(seed: u64) -> Self {
        let mut world = Self {
            random: Random(seed),
            calm: false,
            snapshot: Snapshot {
                now_ms: 1_000 * 60 * MINUTE_MS,
                checks_minutes: 60,
                required: NAMES.iter().map(ToString::to_string).collect(),
                ..Snapshot::default()
            },
            changes: BTreeMap::new(),
            trees: BTreeMap::new(),
            ends: BTreeMap::new(),
            flaked: BTreeSet::new(),
            away: Vec::new(),
            silent: false,
            asked: BTreeMap::new(),
            commits: 0,
            numbers: 0,
            seen: BTreeSet::new(),
        };
        let first = world.commit(Tree::from(["base".into()]));
        world.move_tip(first);
        world
    }

    fn commit(&mut self, tree: Tree) -> String {
        self.commits += 1;
        let commit = format!("commit{}", self.commits);
        self.trees.insert(commit.clone(), tree);
        commit
    }

    fn tip_tree(&self) -> &Tree {
        &self.trees[&self.snapshot.tip.commit]
    }

    fn move_tip(&mut self, commit: String) {
        let ends = self.outcome(0, &commit);
        self.ends.insert(commit.clone(), ends);
        self.snapshot.tip = Tip {
            commit,
            seen_ms: self.snapshot.now_ms,
            checks: each(CheckState::Pending),
        };
    }

    fn failing(&self, tree: &Tree) -> Vec<&'static str> {
        let fixed = |id: &String| {
            tree.iter()
                .filter_map(|other| self.changes.get(other))
                .any(|other| other.fixes.as_ref() == Some(id))
        };
        let mut failing = Vec::new();
        for id in tree {
            let Some(change) = self.changes.get(id).filter(|_| !fixed(id)) else {
                continue;
            };
            failing.extend(change.breaks);
            if tree.contains(&format!("~{id}")) {
                failing.extend(change.breaks_there);
            }
            failing.extend(
                change
                    .breaks_with
                    .as_ref()
                    .filter(|(other, _)| tree.contains(other))
                    .map(|(_, check)| *check),
            );
        }
        failing
    }

    fn outcome(&mut self, pull: u64, commit: &str) -> Vec<Check> {
        let tree = self.trees[commit].clone();
        let failing = self.failing(&tree);
        let flakes = !self.calm && self.random.percent(12);
        let flaky = flakes.then(|| NAMES[self.random.below(2)]);
        let lost = (!self.calm && self.random.percent(12)).then(|| {
            let states = [
                CheckState::Cancelled,
                CheckState::Missing,
                CheckState::NoRun,
            ];
            (NAMES[self.random.below(2)], states[self.random.below(3)])
        });
        NAMES
            .iter()
            .map(|check| {
                let state = if failing.contains(check)
                    || flaky == Some(*check) && self.flaked.insert((pull, name(&tree)))
                {
                    CheckState::Failed
                } else {
                    CheckState::Passed
                };
                let state = match lost {
                    Some((lost, how)) if lost == *check => how,
                    _ => state,
                };
                Check {
                    name: (*check).into(),
                    state,
                }
            })
            .collect()
    }

    fn join(&self, base: &Tree, id: &str, on_candidate: bool) -> Joined {
        if base.contains(id) {
            return Joined::Nothing;
        }
        let change = &self.changes[id];
        let clash = base.iter().any(|other| {
            change.clashes.contains(other)
                || self
                    .changes
                    .get(other)
                    .is_some_and(|other| other.clashes.iter().any(|clash| clash == id))
        });
        if clash {
            return Joined::Conflict;
        }
        let mut tree = base.clone();
        tree.insert(id.into());
        if on_candidate && change.lands_otherwise {
            tree.insert(format!("~{id}"));
        }
        Joined::Tree(tree)
    }

    fn pull(&mut self, number: u64) -> &mut Pull {
        self.snapshot
            .pulls
            .iter_mut()
            .find(|pull| pull.number == number)
            .expect("an action names a pull request of the snapshot")
    }

    fn remove(&mut self, number: u64) -> Pull {
        let at = self
            .snapshot
            .pulls
            .iter()
            .position(|pull| pull.number == number)
            .expect("an action names a pull request of the snapshot");
        self.snapshot.pulls.remove(at)
    }

    fn write_change(&mut self, number: u64) -> String {
        self.commits += 1;
        let id = format!("p{number}-{}", self.commits);
        let others: Vec<String> = self
            .snapshot
            .pulls
            .iter()
            .filter(|pull| pull.number != number)
            .map(|pull| pull.head.clone())
            .chain(self.tip_tree().iter().cloned())
            .collect();
        let mut change = Change {
            lands_otherwise: self.random.percent(20),
            ..Change::default()
        };
        if change.lands_otherwise && self.random.percent(50) {
            change.breaks_there = Some(NAMES[self.random.below(2)]);
        }
        if self.random.percent(12) {
            change.breaks = Some(NAMES[self.random.below(2)]);
        }
        if self.random.percent(15) {
            let other = others[self.random.below(others.len())].clone();
            change.breaks_with = Some((other, NAMES[self.random.below(2)]));
        }
        if self.random.percent(20) {
            change
                .clashes
                .push(others[self.random.below(others.len())].clone());
        }
        if self.random.percent(40) {
            let broken = self.tip_tree().iter().find(|id| {
                id.starts_with('x')
                    && self.changes[*id].breaks.is_some()
                    && !self
                        .tip_tree()
                        .iter()
                        .filter_map(|other| self.changes.get(other))
                        .any(|other| other.fixes.as_ref() == Some(id))
            });
            change.fixes = broken.cloned();
        }
        self.changes.insert(id.clone(), change);
        id
    }

    fn any_pull(&mut self) -> Option<u64> {
        let count = self.snapshot.pulls.len();
        (count > 0).then(|| {
            let at = self.random.below(count);
            self.snapshot.pulls[at].number
        })
    }

    fn event(&mut self) {
        match self.random.below(100) {
            0..=17 => {
                self.numbers += 1;
                let number = self.numbers;
                let head = self.write_change(number);
                let blocks = u32::try_from(self.random.below(3)).unwrap();
                self.snapshot.pulls.push(Pull {
                    number,
                    issue: 1_000 - number,
                    head,
                    blocks,
                    ready_ms: self.snapshot.now_ms,
                    ..Pull::default()
                });
            }
            18..=21 => {
                if let Some(number) = self.any_pull() {
                    let head = self.write_change(number);
                    let keeps_its_place = self.random.percent(50);
                    let pull = self.pull(number);
                    pull.head = head;
                    pull.earlier.clear();
                    if !keeps_its_place {
                        pull.place = Place::Waiting;
                    }
                }
            }
            22..=24 => {
                if let Some(number) = self.any_pull() {
                    self.remove(number);
                }
            }
            25..=27 => self.person_merges(),
            28 => self.person_lands_one_by_hand(),
            29..=33 => {
                if let Some(number) = self.any_pull() {
                    self.commits += 1;
                    self.pull(number).marked = Some(self.commits);
                }
            }
            34..=37 => {
                let mut order: Vec<Named> = self
                    .snapshot
                    .pulls
                    .iter()
                    .map(|pull| Named {
                        pull: pull.number,
                        head: pull.head.clone(),
                    })
                    .collect();
                for at in (1..order.len()).rev() {
                    let other = self.random.below(at + 1);
                    order.swap(at, other);
                }
                self.snapshot.order = Some(order);
            }
            38..=41 => {
                if let Some(mut pull) = self.away.pop() {
                    pull.head = self.write_change(pull.number);
                    pull.ready_ms = self.snapshot.now_ms;
                    self.snapshot.pulls.push(pull);
                }
            }
            42..=45 => {
                let held = |pull: &&mut Pull| pull.place == Place::Held;
                if let Some(pull) = self.snapshot.pulls.iter_mut().find(held) {
                    pull.place = Place::Waiting;
                }
            }
            46..=49 => self.try_again(),
            50..=51 => self.snapshot.pauses.factory ^= true,
            52..=54 => self.snapshot.pauses = Pauses::default(),
            55..=56 => self.run_the_tip_again(),
            57 => self.snapshot.now_ms += 5 * 60 * MINUTE_MS,
            58..=69 => {
                let minutes = self.random.below(30) as u64;
                self.snapshot.now_ms += minutes * MINUTE_MS;
            }
            70..=72 => self.run_a_candidate_again(),
            73..=75 => self.github_is_silent(),
            _ => self.checks_go_on(35),
        }
    }

    fn person_merges(&mut self) {
        self.commits += 1;
        let id = format!("x{}", self.commits);
        let breaks = self.random.percent(45).then(|| NAMES[self.random.below(2)]);
        self.changes.insert(
            id.clone(),
            Change {
                breaks,
                ..Change::default()
            },
        );
        let mut tree = self.tip_tree().clone();
        tree.insert(id);
        let commit = self.commit(tree);
        self.move_tip(commit);
    }

    fn person_lands_one_by_hand(&mut self) {
        let Some(number) = self.any_pull() else {
            return;
        };
        let head = self.pull(number).head.clone();
        if let Joined::Tree(tree) = self.join(self.tip_tree(), &head, false)
            && self.failing(&tree) == self.failing(self.tip_tree())
        {
            let commit = self.commit(tree);
            self.move_tip(commit);
        }
    }

    fn mend_the_tip(&mut self) {
        let broken: Vec<String> = self
            .tip_tree()
            .iter()
            .filter(|id| {
                self.changes
                    .get(*id)
                    .is_some_and(|change| change.breaks.is_some() || change.breaks_with.is_some())
            })
            .cloned()
            .collect();
        let mut tree = self.tip_tree().clone();
        if self.failing(&tree).is_empty() {
            return;
        }
        for (at, id) in broken.into_iter().enumerate() {
            let mend = format!("mend{at}");
            tree.insert(mend.clone());
            self.changes.insert(
                mend,
                Change {
                    fixes: Some(id),
                    ..Change::default()
                },
            );
        }
        assert_eq!(self.failing(&tree), Vec::<&str>::new());
        let commit = self.commit(tree);
        self.move_tip(commit);
    }

    fn run_the_tip_again(&mut self) {
        let commit = self.snapshot.tip.commit.clone();
        let ends = self.outcome(0, &commit);
        self.ends.insert(commit, ends);
        self.snapshot.tip.checks = each(CheckState::Pending);
    }

    fn run_a_candidate_again(&mut self) {
        let failed = |check: &Check| check.state == CheckState::Failed;
        let found = self.snapshot.pulls.iter().find_map(|pull| {
            let candidate = pull.candidate.as_ref()?;
            let Built::Made(content) = &candidate.result else {
                return None;
            };
            let run = candidate.checks.iter().any(failed);
            run.then(|| (pull.number, content.commit.clone()))
        });
        let Some((number, commit)) = found else {
            return;
        };
        self.seen.insert("a person runs a failed check again");
        let again = self.outcome(number, &commit);
        let pull = self.snapshot.pulls.iter_mut();
        let candidate = pull
            .filter(|pull| pull.number == number)
            .find_map(|pull| pull.candidate.as_mut())
            .unwrap();
        let ends = self.ends.get_mut(&commit).unwrap().iter_mut();
        for ((check, end), next) in candidate.checks.iter_mut().zip(ends).zip(again) {
            if failed(check) {
                check.state = CheckState::Pending;
                *end = next;
            }
        }
    }

    fn github_is_silent(&mut self) {
        self.silent = true;
        for _ in 0..self.random.below(20) {
            self.pass();
            self.snapshot.now_ms += MINUTE_MS;
        }
        self.silent = false;
    }

    fn try_again(&mut self) {
        for stop in &mut self.snapshot.stops {
            stop.tried_again = true;
        }
    }

    fn checks_go_on(&mut self, chance: usize) {
        let mut runs: Vec<(&str, &mut Vec<Check>)> = vec![(
            self.snapshot.tip.commit.as_str(),
            &mut self.snapshot.tip.checks,
        )];
        for pull in &mut self.snapshot.pulls {
            if let Some(candidate) = &mut pull.candidate
                && let Built::Made(content) = &candidate.result
            {
                runs.push((&content.commit, &mut candidate.checks));
            }
        }
        for (commit, checks) in runs {
            for (check, end) in checks.iter_mut().zip(&self.ends[commit]) {
                if self.random.percent(chance) {
                    check.state = end.state;
                }
            }
        }
    }

    fn pass(&mut self) {
        for _ in 0..200 {
            let decision = decide(&self.snapshot);
            self.a_pause_only_delays(&decision);
            if decision.actions.is_empty() {
                return;
            }
            let count = |wanted: fn(&Action) -> bool| {
                let wanted = |action: &&Action| wanted(action);
                decision.actions.iter().filter(wanted).count()
            };
            let failed = |check: &Check| check.state == CheckState::Failed;
            if !self.snapshot.tip.checks.iter().any(failed) {
                let builds = count(|action| matches!(action, Action::Build { .. }));
                assert!(builds <= 1, "two builds in one answer");
            }
            let merges = count(|action| matches!(action, Action::Merge { .. }));
            assert!(merges <= 1, "two merges in one answer");
            let only_asks = decision
                .actions
                .iter()
                .all(|action| matches!(action, Action::AskLanding { .. }));
            let before = self.snapshot.clone();
            for action in decision.actions {
                if !self.calm && self.random.percent(6) {
                    self.seen.insert("restart between two actions");
                    return;
                }
                if !self.apply(action) {
                    return;
                }
            }
            if only_asks && self.snapshot == before {
                return;
            }
        }
        panic!("the queue never came to rest: {:#?}", self.snapshot);
    }

    fn a_pause_only_delays(&self, decision: &Decision) {
        let mut paused = self.snapshot.clone();
        paused.pauses.machine = true;
        assert_eq!(decide(&paused).actions, vec![]);
        paused.pauses.machine = false;
        assert_eq!(decide(&paused), *decision);
    }

    fn apply(&mut self, action: Action) -> bool {
        match action {
            Action::Build { .. } => {
                self.seen.insert("build");
                return self.build(action);
            }
            Action::AskLanding {
                pull,
                head,
                build,
                tip,
                waited_ms,
            } => {
                self.seen.insert("ask for the landing");
                assert_eq!(tip, self.snapshot.tip.commit);
                let answer = if self.silent || !self.calm && self.random.percent(25) {
                    None
                } else {
                    Some(match self.join(&self.trees[&tip], &head, false) {
                        Joined::Tree(tree) => Landed::Tree(name(&tree)),
                        Joined::Conflict => Landed::Conflict,
                        Joined::Nothing => Landed::Nothing,
                    })
                };
                let now = self.snapshot.now_ms;
                let candidate = self.pull(pull).candidate.as_mut().unwrap();
                assert_eq!((&candidate.head, candidate.build), (&head, build));
                candidate.landing = Some(Landing {
                    tip: tip.clone(),
                    asked_ms: now,
                    waited_ms,
                    answer,
                });
                let asked = self.asked.entry((pull, build, tip)).or_default();
                asked.insert(now);
            }
            Action::Merge {
                pull,
                head,
                build,
                tip,
                tree,
            } => {
                self.merge(pull, &head, build, tip, tree);
                return false;
            }
            Action::StepOut { pull, why } => {
                self.seen.insert(match &why {
                    StepOut::Failed { .. } => "step out failed",
                    StepOut::Beside { .. } => "step out beside",
                    StepOut::TipRed { .. } => "step out on a red tip",
                    StepOut::Unanswered { .. } => panic!("the rules never step one out so"),
                });
                self.pull(pull).place = Place::Out(why);
            }
            Action::SendBack {
                pull, head, why, ..
            } => {
                assert_eq!(self.pull(pull).head, head);
                self.its_own_fault(&head, &why);
                let mut sent = self.remove(pull);
                assert!(sent.sent_back < SENDS_BACK, "sent back a third time");
                self.seen.insert(match why {
                    Fault::Checks(_) => "sent back for a failure",
                    Fault::Conflict => "sent back for a conflict",
                });
                sent.sent_back += 1;
                sent.place = Place::Waiting;
                sent.candidate = None;
                sent.earlier.clear();
                sent.marked = None;
                self.away.push(sent);
            }
            Action::Hold { pull, head, why } => {
                let kind = match &why {
                    Hold::SentBackTwice(fault) => {
                        self.its_own_fault(&head, fault);
                        assert!(self.pull(pull).sent_back >= SENDS_BACK);
                        "held after two send-backs"
                    }
                    Hold::NothingToMerge => "held with nothing to merge",
                    Hold::BuildRefused(_) => "held for a refused build",
                    Hold::MergeRefused(_) => "held for a refused merge",
                    Hold::AnswerLost => "held for a lost answer",
                    Hold::OtherTree { .. } => "held for another tree",
                    Hold::NoLanding => {
                        let build = self.pull(pull).built;
                        let tip = self.snapshot.tip.commit.clone();
                        let asked = self.asked[&(pull, build, tip)].len();
                        assert!(asked > 5, "{head} was held after {asked} asks");
                        "held with no landing"
                    }
                };
                self.seen.insert(kind);
                self.pull(pull).place = Place::Held;
            }
            Action::Stop(why) => {
                self.seen.insert(match why {
                    Stop::Check { .. } => "stopped for a check",
                    Stop::TipCheck { .. } => "stopped for a check of the tip",
                    Stop::OtherContent { .. } => "stopped for other content",
                });
                self.snapshot.stops.push(Stopped {
                    why,
                    tip: self.snapshot.tip.commit.clone(),
                    tried_again: false,
                });
            }
        }
        true
    }

    fn build(&mut self, action: Action) -> bool {
        let Action::Build {
            pull: number,
            entered,
            head,
            build,
            on,
            failed,
            misses,
        } = action
        else {
            panic!("not a build: {action:?}");
        };
        let joined = self.join(&self.trees[&on], &head, on != self.snapshot.tip.commit);
        let interrupted = !self.calm && self.random.percent(5);
        let refused = !self.calm && self.random.percent(2);
        let result = match joined {
            _ if interrupted => Built::Building,
            _ if refused => Built::Refused("no".into()),
            Joined::Conflict => Built::Conflict,
            Joined::Nothing => Built::Nothing,
            Joined::Tree(tree) => {
                let tree_name = name(&tree);
                let commit = self.commit(tree);
                let ends = self.outcome(number, &commit);
                self.ends.insert(commit.clone(), ends);
                Built::Made(Content {
                    commit,
                    tree: tree_name,
                })
            }
        };
        let now = self.snapshot.now_ms;
        let pull = self.pull(number);
        assert_eq!((&pull.head, pull.built + 1), (&head, build));
        if let Place::Window { entered: before } = pull.place {
            assert_eq!(before, entered, "one in the window moved");
        }
        if let Some(Candidate {
            result: Built::Made(content),
            head: before,
            ..
        }) = pull.candidate.take()
            && before == head
        {
            pull.earlier.push(content);
        }
        pull.place = Place::Window { entered };
        pull.built = build;
        pull.candidate = Some(Candidate {
            build,
            head,
            on,
            result,
            built_ms: now,
            checks: each(CheckState::Pending),
            failed,
            misses,
            landing: None,
            sent: None,
        });
        let places: Vec<u64> = self
            .snapshot
            .pulls
            .iter()
            .filter_map(|pull| match pull.place {
                Place::Window { entered } => Some(entered),
                _ => None,
            })
            .collect();
        assert!(places.len() <= WINDOW, "{} are being tested", places.len());
        assert_eq!(
            places.iter().collect::<BTreeSet<_>>().len(),
            places.len(),
            "two have one place"
        );
        !interrupted
    }

    fn its_own_fault(&self, head: &str, why: &Fault) {
        let tip = self.tip_tree();
        match (why, self.join(tip, head, false)) {
            (Fault::Conflict, Joined::Conflict) => {}
            (Fault::Checks(checks), Joined::Tree(tree)) => {
                let on_the_tip = self.failing(tip);
                let its_own = |check: &&str| !on_the_tip.contains(check);
                assert!(
                    self.failing(&tree).iter().any(its_own),
                    "{head} was blamed for {checks:?} on {}",
                    name(tip)
                );
            }
            _ => panic!("{head} was blamed for {why:?} on {}", name(tip)),
        }
    }

    fn merge(&mut self, number: u64, head: &str, build: u32, onto: String, tree: String) {
        assert_eq!(onto, self.snapshot.tip.commit);
        let pull = self.pull(number).clone();
        let candidate = pull.candidate.clone().unwrap();
        assert_eq!((pull.head.as_str(), pull.built), (head, build));
        assert_eq!((candidate.head.as_str(), candidate.build), (head, build));
        let Built::Made(content) = candidate.result else {
            panic!("{head} has no candidate");
        };
        let Joined::Tree(landing) = self.join(self.tip_tree(), head, false) else {
            panic!("{head} does not merge into the tip");
        };
        assert_eq!(name(&landing), tree, "other content lands on this tip");
        assert_eq!(content.tree, tree, "other content was tested");
        assert_eq!(self.trees[&content.commit], landing);
        for check in &self.ends[&content.commit] {
            assert_eq!(check.state, CheckState::Passed, "{head}: {}", check.name);
        }
        assert_eq!(candidate.checks, each(CheckState::Passed));
        assert_eq!(self.failing(&landing), Vec::<&str>::new());

        let chance = if self.calm {
            99
        } else {
            self.random.below(100)
        };
        let refused = match chance {
            0..=2 => Some(Sent::Lost),
            3..=5 => Some(Sent::Refused {
                tip: onto.clone(),
                words: "no".into(),
            }),
            _ => None,
        };
        if refused.is_some() {
            self.pull(number).candidate.as_mut().unwrap().sent = refused;
            return;
        }
        if (6..=11).contains(&chance) {
            self.person_merges();
        }
        let Joined::Tree(mut landed) = self.join(self.tip_tree(), head, false) else {
            panic!("what a person merges clashes with nothing");
        };
        if (12..=14).contains(&chance) {
            landed.insert(format!("~landed-{head}"));
        }
        self.seen.insert("merge");
        let parent = self.snapshot.tip.commit.clone();
        let tree = name(&landed);
        let commit = self.commit(landed);
        self.move_tip(commit.clone());
        self.remove(number);
        self.snapshot.merged = Some(Merged {
            pull: number,
            onto,
            parent,
            landed: Content { commit, tree },
            candidate: content,
            earlier: pull.earlier,
        });
    }

    fn settle(&mut self) {
        self.calm = true;
        self.snapshot.pauses = Pauses::default();
        for commit in self.ends.keys().cloned().collect::<Vec<_>>() {
            let ends = self.outcome(0, &commit);
            self.ends.insert(commit, ends);
        }
        self.run_the_tip_again();
        self.mend_the_tip();
        for round in 0..CALM_ROUNDS {
            self.pass();
            self.checks_go_on(100);
            self.snapshot.now_ms += 20 * MINUTE_MS;
            if round < PRESSES {
                self.try_again();
            }
        }
        let left: Vec<&Pull> = self
            .snapshot
            .pulls
            .iter()
            .filter(|pull| pull.place != Place::Held)
            .collect();
        assert!(left.is_empty(), "left behind: {left:#?}");
    }
}

#[test]
fn every_history_merges_only_what_passed_blames_only_the_guilty_and_comes_to_rest() {
    let mut seen = BTreeSet::new();
    for seed in SEEDS {
        let _printed = Printed(seed);
        let mut world = World::new(seed);
        for _ in 0..EVENTS {
            world.event();
            world.pass();
        }
        world.settle();
        seen.append(&mut world.seen);
    }
    assert_eq!(
        seen.into_iter().collect::<Vec<_>>(),
        vec![
            "a person runs a failed check again",
            "ask for the landing",
            "build",
            "held after two send-backs",
            "held for a lost answer",
            "held for a refused build",
            "held for a refused merge",
            "held with no landing",
            "held with nothing to merge",
            "merge",
            "restart between two actions",
            "sent back for a conflict",
            "sent back for a failure",
            "step out beside",
            "step out failed",
            "step out on a red tip",
            "stopped for a check",
            "stopped for a check of the tip",
            "stopped for other content",
        ],
        "a history of each kind was expected"
    );
}
