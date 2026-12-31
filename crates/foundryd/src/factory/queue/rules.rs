use foundry_proto::factory::IssueKey;
use std::cmp::Reverse;

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;

pub(super) const MINUTE_MS: u64 = 60_000;
const STARVED_MS: u64 = 4 * 60 * MINUTE_MS;
pub(super) const BETWEEN_ASKS_MS: u64 = 2 * MINUTE_MS;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub now_ms: u64,
    pub pulls: Vec<Pull>,
    pub order: Option<Vec<Named>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pull {
    pub number: u64,
    pub issue: IssueKey,
    pub head: String,
    pub blocks: u32,
    pub ready_ms: u64,
    pub marked: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub pull: u64,
    pub head: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pauses {
    pub factory: bool,
    pub project: bool,
    pub machine: bool,
}

pub fn line(snapshot: &Snapshot) -> Vec<u64> {
    let mut pulls: Vec<&Pull> = snapshot.pulls.iter().collect();
    pulls.sort_by_key(|pull| rank(snapshot, pull));
    pulls.into_iter().map(|pull| pull.number).collect()
}

fn rank(snapshot: &Snapshot, pull: &Pull) -> impl Ord + use<> {
    let waited = snapshot.now_ms.saturating_sub(pull.ready_ms);
    let starved = waited > STARVED_MS;
    let ordered = snapshot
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
