use std::cmp::Reverse;

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;

pub const WINDOW: usize = 3;
pub const SENDS_BACK: u32 = 2;

pub(super) const MINUTE_MS: u64 = 60_000;
const STARVED_MS: u64 = 4 * 60 * MINUTE_MS;
pub(super) const LANDING_MS: u64 = 10 * MINUTE_MS;
pub(super) const BETWEEN_ASKS_MS: u64 = 2 * MINUTE_MS;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub now_ms: u64,
    pub checks_minutes: u64,
    pub required: Vec<String>,
    pub tip: Tip,
    pub merged: Option<Merged>,
    pub pulls: Vec<Pull>,
    pub order: Option<Vec<Named>>,
    pub stops: Vec<Stopped>,
    pub pauses: Pauses,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tip {
    pub commit: String,
    pub seen_ms: u64,
    pub checks: Vec<Check>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub state: CheckState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    Passed,
    Failed,
    Pending,
    Cancelled,
    Missing,
    NoRun,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Content {
    pub commit: String,
    pub tree: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Merged {
    pub pull: u64,
    pub onto: String,
    pub parent: String,
    pub landed: Content,
    pub candidate: Content,
    pub earlier: Vec<Content>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pull {
    pub number: u64,
    pub issue: u64,
    pub head: String,
    pub blocks: u32,
    pub ready_ms: u64,
    pub marked: Option<u64>,
    pub sent_back: u32,
    pub place: Place,
    pub built: u32,
    pub candidate: Option<Candidate>,
    pub earlier: Vec<Content>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    Waiting,
    Window {
        entered: u64,
    },
    Out(StepOut),
    Held,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub build: u32,
    pub head: String,
    pub on: String,
    pub result: Built,
    pub built_ms: u64,
    pub checks: Vec<Check>,
    pub failed: Option<Failure>,
    pub misses: u32,
    pub landing: Option<Landing>,
    pub sent: Option<Sent>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub tree: String,
    pub checks: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Built {
    Building,
    Made(Content),
    Conflict,
    Nothing,
    Refused(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Landing {
    pub tip: String,
    pub asked_ms: u64,
    pub waited_ms: u64,
    pub answer: Option<Landed>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Landed {
    Tree(String),
    Conflict,
    Nothing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sent {
    Refused { tip: String, words: String },
    Lost,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub pull: u64,
    pub head: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stopped {
    pub why: Stop,
    pub tip: String,
    pub tried_again: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    Check {
        check: String,
        candidates: Vec<String>,
    },
    TipCheck {
        check: String,
        candidates: Vec<String>,
    },
    OtherContent {
        pull: u64,
        commit: String,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pauses {
    pub factory: bool,
    pub project: bool,
    pub machine: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Decision {
    pub actions: Vec<Action>,
    pub notices: Vec<Notice>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Build {
        pull: u64,
        entered: u64,
        head: String,
        build: u32,
        on: String,
        failed: Option<Failure>,
        misses: u32,
    },
    AskLanding {
        pull: u64,
        head: String,
        build: u32,
        tip: String,
        waited_ms: u64,
    },
    Merge {
        pull: u64,
        head: String,
        build: u32,
        tip: String,
        tree: String,
    },
    StepOut {
        pull: u64,
        why: StepOut,
    },
    SendBack {
        pull: u64,
        head: String,
        build: u32,
        why: Fault,
    },
    Hold {
        pull: u64,
        head: String,
        why: Hold,
    },
    Stop(Stop),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepOut {
    Failed { checks: Vec<String> },
    Beside { pull: u64 },
    TipRed { checks: Vec<String> },
    Unanswered { out_ms: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    Checks(Vec<String>),
    Conflict,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hold {
    SentBackTwice(Fault),
    NothingToMerge,
    BuildRefused(String),
    MergeRefused(String),
    AnswerLost,
    NoLanding,
    OtherTree { landing: String, candidate: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Paused,
    Stopped(Stop),
    TipRed {
        checks: Vec<String>,
    },
    WaitingForCheck {
        pull: u64,
        check: String,
        minutes: u64,
    },
    WaitingForLanding {
        pull: u64,
    },
    LandedUntested {
        pull: u64,
    },
}

pub fn decide(snapshot: &Snapshot) -> Decision {
    let pauses = snapshot.pauses;
    if pauses.factory || pauses.project || pauses.machine {
        return Decision {
            actions: Vec::new(),
            notices: vec![Notice::Paused],
        };
    }
    let stopped = |stopped: &&Stopped| {
        let holds =
            matches!(stopped.why, Stop::OtherContent { .. }) || stopped.tip == snapshot.tip.commit;
        holds && !stopped.tried_again
    };
    if let Some(stopped) = snapshot.stops.iter().find(stopped) {
        return Decision {
            actions: Vec::new(),
            notices: vec![Notice::Stopped(stopped.why.clone())],
        };
    }
    if snapshot.required.is_empty() {
        return Decision::default();
    }
    let other_content = snapshot.merged.as_ref().and_then(Merged::other_content);
    if let Some(stop) = other_content
        && !snapshot.stops.iter().any(|stopped| stopped.why == stop)
    {
        return Decision {
            actions: vec![Action::Stop(stop)],
            notices: Vec::new(),
        };
    }
    Pass::new(snapshot).run()
}

pub fn line(snapshot: &Snapshot) -> Vec<u64> {
    let pass = Pass::new(snapshot);
    let mut window: Vec<(u64, u64)> = Vec::new();
    let mut behind: Vec<&Pull> = Vec::new();
    for pull in &snapshot.pulls {
        match pull.place {
            Place::Window { entered } => window.push((entered, pull.number)),
            Place::Waiting | Place::Out(_) => behind.push(pull),
            Place::Held => {}
        }
    }
    window.sort_unstable();
    behind.sort_by_cached_key(|pull| pass.rank(pull));
    let window = window.into_iter().map(|(_, number)| number);
    window
        .chain(behind.into_iter().map(|pull| pull.number))
        .collect()
}

impl Merged {
    fn other_content(&self) -> Option<Stop> {
        let other = self.parent == self.onto && self.landed.tree != self.candidate.tree;
        other.then(|| Stop::OtherContent {
            pull: self.pull,
            commit: self.landed.commit.clone(),
        })
    }

    fn matched(&self) -> bool {
        self.parent == self.onto && self.landed.tree == self.candidate.tree
    }
}

impl Candidate {
    fn tries(&self) -> Tries {
        Tries {
            failed: self.failed.clone(),
            misses: self.misses,
        }
    }

    fn failed_before(&self, content: &Content) -> &[String] {
        self.failed
            .as_ref()
            .filter(|failure| failure.tree == content.tree)
            .map_or(&[], |failure| &failure.checks)
    }
}

impl Pull {
    fn current(&self) -> Option<&Candidate> {
        self.candidate
            .as_ref()
            .filter(|candidate| candidate.head == self.head)
    }
}

#[derive(PartialEq, Eq)]
enum Base {
    Tip,
    Landed,
    Ahead { pull: u64, commit: String },
    Gone,
}

struct Standing<'a> {
    pull: u64,
    content: &'a Content,
    earlier: &'a [Content],
}

enum Settled {
    Same,
    Differs,
    Asked,
    Left,
}

#[derive(Default)]
struct Tries {
    failed: Option<Failure>,
    misses: u32,
}

struct Unanswered {
    check: String,
    candidate: String,
    tried_again: bool,
}

struct Pass<'a> {
    snapshot: &'a Snapshot,
    red: Vec<String>,
    landed: Option<&'a Merged>,
    places: Vec<(u64, u64)>,
    standing: Vec<Standing<'a>>,
    building: bool,
    merging: bool,
    unanswered: Vec<Unanswered>,
    tip_unanswered: Vec<Unanswered>,
    decision: Decision,
}

fn stands_for(commit: &str, content: &Content, earlier: &[Content]) -> bool {
    commit == content.commit
        || earlier
            .iter()
            .any(|before| before.commit == commit && before.tree == content.tree)
}

fn unanswered(state: CheckState) -> bool {
    matches!(
        state,
        CheckState::Cancelled | CheckState::Missing | CheckState::NoRun
    )
}

impl<'a> Pass<'a> {
    fn new(snapshot: &'a Snapshot) -> Self {
        let landed = snapshot
            .merged
            .as_ref()
            .filter(|merged| merged.matched() && merged.landed.commit == snapshot.tip.commit);
        let mut pass = Self {
            snapshot,
            red: Vec::new(),
            landed,
            places: Vec::new(),
            standing: Vec::new(),
            building: false,
            merging: false,
            unanswered: Vec::new(),
            tip_unanswered: Vec::new(),
            decision: Decision::default(),
        };
        pass.red = pass.with_state(&snapshot.tip.checks, |state| state == CheckState::Failed);
        pass
    }

    fn run(mut self) -> Decision {
        self.tell_about_the_tip();
        let mut window: Vec<(u64, &Pull)> = self
            .snapshot
            .pulls
            .iter()
            .filter_map(|pull| match pull.place {
                Place::Window { entered } => Some((entered, pull)),
                _ => None,
            })
            .collect();
        window.sort_by_key(|(entered, pull)| (*entered, pull.number));
        for (entered, pull) in window {
            self.test(pull, entered);
        }
        let mut entrants = Vec::new();
        for pull in &self.snapshot.pulls {
            if let Some(on_the_tip) = self.may_enter(pull) {
                entrants.push((pull, on_the_tip));
            }
        }
        entrants.sort_by_key(|(pull, _)| self.rank(pull));
        for (pull, on_the_tip) in entrants {
            self.enter(pull, on_the_tip);
        }
        self.stop_for_a_check();
        self.decision
    }

    fn tell_about_the_tip(&mut self) {
        let tip = &self.snapshot.tip;
        if !self.red.is_empty() {
            self.decision.notices.push(Notice::TipRed {
                checks: self.red.clone(),
            });
        }
        if let Some(merged) = &self.snapshot.merged {
            let gap = merged.parent != merged.onto && merged.landed.commit == tip.commit;
            let unfinished =
                self.snapshot.required.iter().any(|check| {
                    self.state(&tip.checks, check, tip.seen_ms) == CheckState::Pending
                });
            if gap && unfinished {
                self.decision
                    .notices
                    .push(Notice::LandedUntested { pull: merged.pull });
            }
        }
    }

    fn rank(&self, pull: &Pull) -> impl Ord + use<> {
        let waited = self.snapshot.now_ms.saturating_sub(pull.ready_ms);
        let starved = waited > STARVED_MS;
        let ordered = self
            .snapshot
            .order
            .iter()
            .flatten()
            .position(|named| named.pull == pull.number && named.head == pull.head);
        (
            pull.marked.unwrap_or(u64::MAX),
            if starved { pull.ready_ms } else { u64::MAX },
            ordered.unwrap_or(usize::MAX),
            Reverse(pull.blocks),
            pull.ready_ms,
            pull.issue,
            pull.number,
        )
    }

    fn overdue(&self, since_ms: u64) -> bool {
        let limit = self.snapshot.checks_minutes.saturating_mul(MINUTE_MS);
        self.snapshot.now_ms.saturating_sub(since_ms) >= limit
    }

    fn state(&self, checks: &[Check], name: &str, since_ms: u64) -> CheckState {
        let state = checks
            .iter()
            .find(|check| check.name == name)
            .map_or(CheckState::NoRun, |check| check.state);
        if state == CheckState::NoRun && !self.overdue(since_ms) {
            return CheckState::Pending;
        }
        state
    }

    fn with_state(&self, checks: &[Check], wanted: impl Fn(CheckState) -> bool) -> Vec<String> {
        self.snapshot
            .required
            .iter()
            .filter(|name| {
                checks
                    .iter()
                    .any(|check| check.name == **name && wanted(check.state))
            })
            .cloned()
            .collect()
    }

    fn tip_state(&self, check: &str) -> CheckState {
        let tip = &self.snapshot.tip;
        match self.state(&tip.checks, check, tip.seen_ms) {
            CheckState::Failed => CheckState::Failed,
            _ if self.landed.is_some() => CheckState::Passed,
            state => state,
        }
    }

    fn not_red(&self, checks: &[String]) -> Vec<String> {
        checks
            .iter()
            .filter(|check| !self.red.contains(check))
            .cloned()
            .collect()
    }

    fn passed_on_the_tip(&self, checks: &[String]) -> Vec<String> {
        checks
            .iter()
            .filter(|check| self.tip_state(check) == CheckState::Passed)
            .cloned()
            .collect()
    }

    fn base(&self, on: &str) -> Base {
        if on == self.snapshot.tip.commit {
            return Base::Tip;
        }
        let landed = |merged: &&Merged| stands_for(on, &merged.candidate, &merged.earlier);
        if self.landed.filter(landed).is_some() {
            return Base::Landed;
        }
        self.standing
            .iter()
            .filter(|_| self.red.is_empty())
            .find(|ahead| stands_for(on, ahead.content, ahead.earlier))
            .map_or(Base::Gone, |ahead| Base::Ahead {
                pull: ahead.pull,
                commit: ahead.content.commit.clone(),
            })
    }

    fn test(&mut self, pull: &'a Pull, entered: u64) {
        let Some(candidate) = pull.current() else {
            return self.build_afresh(pull, entered);
        };
        if let Some(why) = self.refusal(candidate) {
            return self.hold(pull, why);
        }
        let base = self.base(&candidate.on);
        let tries = candidate.tries();
        match (&candidate.result, &base) {
            (_, Base::Gone) => self.build_afresh(pull, entered),
            (Built::Refused(words), _) => self.hold(pull, Hold::BuildRefused(words.clone())),
            (Built::Building, _) => self.build_again(pull, entered, base, tries),
            (Built::Conflict | Built::Nothing, Base::Ahead { pull: beside, .. }) => {
                self.step_out(pull, StepOut::Beside { pull: *beside });
            }
            (Built::Conflict | Built::Nothing, Base::Landed) => {
                self.build_again(pull, entered, base, Tries::default());
            }
            (Built::Conflict, Base::Tip) => self.send_back(pull, candidate, Fault::Conflict),
            (Built::Nothing, Base::Tip) => self.hold(pull, Hold::NothingToMerge),
            (Built::Made(content), _) => {
                if let Some(why) = other_tree(candidate, content, &base) {
                    return self.hold(pull, why);
                }
                self.read_checks(pull, entered, candidate, content, base, tries);
            }
        }
    }

    fn refusal(&self, candidate: &Candidate) -> Option<Hold> {
        match &candidate.sent {
            Some(Sent::Lost) => Some(Hold::AnswerLost),
            Some(Sent::Refused { tip, words }) if *tip == self.snapshot.tip.commit => {
                Some(Hold::MergeRefused(words.clone()))
            }
            _ => None,
        }
    }

    fn read_checks(
        &mut self,
        pull: &'a Pull,
        entered: u64,
        candidate: &'a Candidate,
        content: &'a Content,
        base: Base,
        tries: Tries,
    ) {
        let failed = self.with_state(&candidate.checks, |state| state == CheckState::Failed);
        let own = self.not_red(&failed);
        if !own.is_empty() {
            if self.not_red(candidate.failed_before(content)).is_empty() {
                let failed = Some(Failure {
                    tree: content.tree.clone(),
                    checks: own,
                });
                return self.build_again(pull, entered, base, Tries { failed, ..tries });
            }
            return self.judge(pull, candidate, content, base, own);
        }
        let states: Vec<(&String, CheckState)> = self
            .snapshot
            .required
            .iter()
            .map(|check| {
                let state = self.state(&candidate.checks, check, candidate.built_ms);
                (check, state)
            })
            .collect();
        let pending = states
            .iter()
            .any(|(_, state)| *state == CheckState::Pending);
        if !failed.is_empty() && !pending {
            return self.step_out(pull, StepOut::TipRed { checks: failed });
        }
        let missed = states.iter().find(|(_, state)| unanswered(*state));
        if let Some((check, _)) = missed.filter(|_| failed.is_empty()) {
            if tries.misses == 0 {
                let misses = tries.misses + 1;
                return self.build_again(pull, entered, base, Tries { misses, ..tries });
            }
            let tried_again = self.tried_again(&content.commit);
            self.unanswered.push(Unanswered {
                check: (*check).clone(),
                candidate: content.commit.clone(),
                tried_again,
            });
            if tried_again {
                return self.build_afresh(pull, entered);
            }
        }
        let minutes = self.snapshot.now_ms.saturating_sub(candidate.built_ms) / MINUTE_MS;
        for (check, state) in &states {
            if *state == CheckState::Pending && self.overdue(candidate.built_ms) {
                self.decision.notices.push(Notice::WaitingForCheck {
                    pull: pull.number,
                    check: (*check).clone(),
                    minutes,
                });
            }
        }
        let passed = states.iter().all(|(_, state)| *state == CheckState::Passed);
        let first = self.places.is_empty() || !self.red.is_empty();
        if passed && first && !self.merging {
            match self.settle(pull, candidate, content, &base) {
                Settled::Same => self.merge(pull, candidate, content),
                Settled::Asked => {}
                Settled::Differs => {
                    return self.build_again(pull, entered, base, Tries::default());
                }
                Settled::Left => return,
            }
        }
        self.places.push((pull.number, entered));
        self.standing.push(Standing {
            pull: pull.number,
            content,
            earlier: &pull.earlier,
        });
    }

    fn judge(
        &mut self,
        pull: &Pull,
        candidate: &Candidate,
        content: &Content,
        base: Base,
        own: Vec<String>,
    ) {
        let guilty = self
            .guilty(&own, candidate.failed_before(content))
            .filter(|_| base == Base::Tip);
        match guilty {
            Some(guilty) => self.send_back(pull, candidate, Fault::Checks(guilty)),
            None => self.step_out(pull, StepOut::Failed { checks: own }),
        }
    }

    fn guilty(&self, failed: &[String], before: &[String]) -> Option<Vec<String>> {
        let guilty = self.passed_on_the_tip(failed);
        let twice = !guilty.is_empty() && !self.passed_on_the_tip(before).is_empty();
        twice.then_some(guilty)
    }

    fn settle(
        &mut self,
        pull: &Pull,
        candidate: &Candidate,
        content: &Content,
        base: &Base,
    ) -> Settled {
        if *base == Base::Tip {
            return Settled::Same;
        }
        let tip = &self.snapshot.tip.commit;
        let asked = candidate
            .landing
            .as_ref()
            .filter(|landing| landing.tip == *tip);
        match asked.and_then(|landing| landing.answer.as_ref()) {
            Some(Landed::Tree(tree)) if *tree == content.tree => return Settled::Same,
            Some(Landed::Tree(_)) => return Settled::Differs,
            Some(Landed::Conflict) => {
                self.send_back(pull, candidate, Fault::Conflict);
                return Settled::Left;
            }
            Some(Landed::Nothing) => {
                self.hold(pull, Hold::NothingToMerge);
                return Settled::Left;
            }
            None => {}
        }
        let mut waited_ms = 0;
        if let Some(landing) = asked {
            if landing.waited_ms >= LANDING_MS {
                self.hold(pull, Hold::NoLanding);
                return Settled::Left;
            }
            let since_ms = self.snapshot.now_ms.saturating_sub(landing.asked_ms);
            waited_ms = landing.waited_ms + since_ms.min(BETWEEN_ASKS_MS);
            self.decision
                .notices
                .push(Notice::WaitingForLanding { pull: pull.number });
        }
        self.decision.actions.push(Action::AskLanding {
            pull: pull.number,
            head: pull.head.clone(),
            build: candidate.build,
            tip: tip.clone(),
            waited_ms,
        });
        Settled::Asked
    }

    fn may_enter(&mut self, pull: &'a Pull) -> Option<bool> {
        let out = match &pull.place {
            Place::Waiting => return Some(false),
            Place::Window { .. } | Place::Held => return None,
            Place::Out(out) => out,
        };
        let Some(candidate) = pull.current() else {
            return Some(false);
        };
        let base = self.base(&candidate.on);
        let failed = self.with_state(&candidate.checks, |state| state == CheckState::Failed);
        match out {
            StepOut::Unanswered { out_ms } => {
                let since_ms = self.snapshot.now_ms.saturating_sub(*out_ms);
                (since_ms >= LANDING_MS).then_some(false)
            }
            StepOut::Beside { pull: beside } => {
                let there = self.places.iter().any(|(pull, _)| pull == beside);
                (!there || !self.red.is_empty()).then_some(false)
            }
            StepOut::TipRed { .. } => {
                let tried = matches!(base, Base::Tip | Base::Landed);
                let still_red = !failed.is_empty() && self.not_red(&failed).is_empty();
                (!tried || !still_red).then_some(false)
            }
            StepOut::Failed { .. } => match (&candidate.result, &base) {
                _ if failed.is_empty() => Some(false),
                (Built::Made(_), Base::Ahead { .. }) => None,
                (Built::Made(content), Base::Tip | Base::Landed) => {
                    self.judge_again(pull, candidate, content, &base, failed)
                }
                _ => Some(false),
            },
        }
    }

    fn judge_again(
        &mut self,
        pull: &Pull,
        candidate: &Candidate,
        content: &Content,
        base: &Base,
        failed: Vec<String>,
    ) -> Option<bool> {
        let before = candidate.failed_before(content);
        if !self.not_red(&failed).is_empty() && self.not_red(before).is_empty() {
            return Some(false);
        }
        if let Some(guilty) = self.guilty(&failed, before) {
            return match self.settle(pull, candidate, content, base) {
                Settled::Same => {
                    self.send_back(pull, candidate, Fault::Checks(guilty));
                    None
                }
                Settled::Differs => Some(true),
                Settled::Asked | Settled::Left => None,
            };
        }
        if self.tried_again(&content.commit) {
            return Some(false);
        }
        let wanted = if self.passed_on_the_tip(&failed).is_empty() {
            &failed[..]
        } else {
            before
        };
        if self.red.is_empty() && wanted.iter().all(|check| unanswered(self.tip_state(check))) {
            self.tip_unanswered.push(Unanswered {
                check: wanted.first()?.clone(),
                candidate: content.commit.clone(),
                tried_again: false,
            });
        }
        None
    }

    fn enter(&mut self, pull: &Pull, on_the_tip: bool) {
        let green = self.red.is_empty();
        let wait = if green { self.building } else { self.merging };
        if wait || self.places.len() >= WINDOW {
            return;
        }
        let last = self.places.iter().map(|(_, entered)| *entered).max();
        let entered = last.unwrap_or(0) + 1;
        let on = if on_the_tip {
            self.snapshot.tip.commit.clone()
        } else {
            self.next_base()
        };
        self.build(pull, entered, on, self.tries_kept(pull));
    }

    fn tries_kept(&self, pull: &Pull) -> Tries {
        let aside = matches!(pull.place, Place::Out(StepOut::Unanswered { .. }));
        pull.current()
            .filter(|candidate| aside && self.base(&candidate.on) != Base::Gone)
            .map(Candidate::tries)
            .unwrap_or_default()
    }

    fn next_base(&self) -> String {
        self.standing
            .last()
            .filter(|_| self.red.is_empty())
            .map_or(&self.snapshot.tip.commit, |ahead| &ahead.content.commit)
            .clone()
    }

    fn build_afresh(&mut self, pull: &Pull, entered: u64) {
        self.build(pull, entered, self.next_base(), Tries::default());
    }

    fn build_again(&mut self, pull: &Pull, entered: u64, base: Base, tries: Tries) {
        let on = match base {
            Base::Ahead { commit, .. } => commit,
            _ => self.snapshot.tip.commit.clone(),
        };
        self.build(pull, entered, on, tries);
    }

    fn build(&mut self, pull: &Pull, entered: u64, on: String, tries: Tries) {
        self.places.push((pull.number, entered));
        if self.building && self.red.is_empty() {
            return;
        }
        self.building = true;
        self.decision.actions.push(Action::Build {
            pull: pull.number,
            entered,
            head: pull.head.clone(),
            build: pull.built + 1,
            on,
            failed: tries.failed,
            misses: tries.misses,
        });
    }

    fn merge(&mut self, pull: &Pull, candidate: &Candidate, content: &Content) {
        self.merging = true;
        self.decision.actions.push(Action::Merge {
            pull: pull.number,
            head: pull.head.clone(),
            build: candidate.build,
            tip: self.snapshot.tip.commit.clone(),
            tree: content.tree.clone(),
        });
    }

    fn step_out(&mut self, pull: &Pull, why: StepOut) {
        self.decision.actions.push(Action::StepOut {
            pull: pull.number,
            why,
        });
    }

    fn hold(&mut self, pull: &Pull, why: Hold) {
        self.decision.actions.push(Action::Hold {
            pull: pull.number,
            head: pull.head.clone(),
            why,
        });
    }

    fn send_back(&mut self, pull: &Pull, candidate: &Candidate, why: Fault) {
        if pull.sent_back >= SENDS_BACK {
            return self.hold(pull, Hold::SentBackTwice(why));
        }
        self.decision.actions.push(Action::SendBack {
            pull: pull.number,
            head: pull.head.clone(),
            build: candidate.build,
            why,
        });
    }

    fn tried_again(&self, commit: &str) -> bool {
        self.snapshot.stops.iter().any(|stopped| {
            let (Stop::Check { candidates, .. } | Stop::TipCheck { candidates, .. }) = &stopped.why
            else {
                return false;
            };
            stopped.tried_again && candidates.iter().any(|candidate| candidate == commit)
        })
    }

    fn stop_for_a_check(&mut self) {
        if let Some(first) = self.unanswered.iter().find(|missed| !missed.tried_again) {
            let stop = Stop::Check {
                check: first.check.clone(),
                candidates: candidates(&self.unanswered),
            };
            self.decision.actions = vec![Action::Stop(stop)];
            return;
        }
        let idle = self.decision.actions.is_empty() && self.places.is_empty();
        if let Some(first) = self.tip_unanswered.first().filter(|_| idle) {
            let stop = Stop::TipCheck {
                check: first.check.clone(),
                candidates: candidates(&self.tip_unanswered),
            };
            self.decision.actions = vec![Action::Stop(stop)];
        }
    }
}

fn other_tree(candidate: &Candidate, content: &Content, base: &Base) -> Option<Hold> {
    let landing = candidate.landing.as_ref()?;
    if *base != Base::Tip || landing.tip != candidate.on {
        return None;
    }
    match &landing.answer {
        Some(Landed::Tree(tree)) if *tree != content.tree => Some(Hold::OtherTree {
            landing: tree.clone(),
            candidate: content.tree.clone(),
        }),
        _ => None,
    }
}

fn candidates(unanswered: &[Unanswered]) -> Vec<String> {
    unanswered
        .iter()
        .map(|missed| missed.candidate.clone())
        .collect()
}
