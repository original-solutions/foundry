#[cfg(test)]
mod histories;
#[cfg(test)]
mod tests;

pub const WINDOW: usize = 3;
pub const SENDS_BACK: u32 = 2;

const MINUTE_MS: u64 = 60_000;
const STARVED_MS: u64 = 4 * 60 * MINUTE_MS;
const LANDING_MS: u64 = 10 * MINUTE_MS;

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
    pub failures: u32,
    pub misses: u32,
    pub landing: Option<Landing>,
    pub sent: Option<Sent>,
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
        failures: u32,
        misses: u32,
    },
    AskLanding {
        pull: u64,
        head: String,
        build: u32,
        tip: String,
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
    LandsAnother { candidate: String, landing: String },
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

pub fn decide(_snapshot: &Snapshot) -> Decision {
    Decision::default()
}
