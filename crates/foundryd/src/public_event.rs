use serde::{Serialize, Serializer};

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

#[cfg(test)]
impl schemars::JsonSchema for PublicEvent {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "PublicEvent".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "type": "string", "enum": Self::ALL.map(Self::name) })
    }
}

impl Serialize for PublicEvent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct Payload {
    #[cfg_attr(test, schemars(extend("const" = CONTRACT)))]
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
    #[cfg_attr(test, schemars(with = "String"))]
    pub head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, schemars(with = "String"))]
    pub pull_request: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, schemars(with = "String"))]
    pub code: Option<String>,
    pub link: String,
}
