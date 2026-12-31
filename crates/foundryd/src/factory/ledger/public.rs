use foundry_proto::factory::RunEvent;
use serde::{Serialize, Serializer};

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;

pub const CONTRACT: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PublicEvent {
    RunClaimed,
    RunNeedsInfo,
    RunStuck,
    RunEnded,
    BuildStarted,
    BuildPullRequest,
    GatePassed,
    GateFailed,
    ReviewPassed,
    ReviewFindings,
    PullRequestReady,
    PullRequestMerged,
}

impl PublicEvent {
    pub const ALL: [PublicEvent; 12] = [
        PublicEvent::RunClaimed,
        PublicEvent::RunNeedsInfo,
        PublicEvent::RunStuck,
        PublicEvent::RunEnded,
        PublicEvent::BuildStarted,
        PublicEvent::BuildPullRequest,
        PublicEvent::GatePassed,
        PublicEvent::GateFailed,
        PublicEvent::ReviewPassed,
        PublicEvent::ReviewFindings,
        PublicEvent::PullRequestReady,
        PublicEvent::PullRequestMerged,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            PublicEvent::RunClaimed => "run.claimed",
            PublicEvent::RunNeedsInfo => "run.needs_info",
            PublicEvent::RunStuck => "run.stuck",
            PublicEvent::RunEnded => "run.ended",
            PublicEvent::BuildStarted => "build.started",
            PublicEvent::BuildPullRequest => "build.pull_request",
            PublicEvent::GatePassed => "gate.passed",
            PublicEvent::GateFailed => "gate.failed",
            PublicEvent::ReviewPassed => "review.passed",
            PublicEvent::ReviewFindings => "review.findings",
            PublicEvent::PullRequestReady => "pull_request.ready",
            PublicEvent::PullRequestMerged => "pull_request.merged",
        }
    }
}

impl Serialize for PublicEvent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Place<'a> {
    pub project: &'a str,
    pub address: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Payload {
    pub contract: u32,
    pub id: String,
    pub event: PublicEvent,
    pub seq: u64,
    pub at: String,
    pub project: String,
    pub repo: String,
    pub issue: String,
    pub run: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub link: String,
}

type Reads = fn(&RunEvent) -> bool;

pub const TABLE: [(PublicEvent, Reads); 0] = [];

pub fn payloads(_events: &[RunEvent], _place: Place<'_>) -> Vec<Payload> {
    Vec::new()
}
