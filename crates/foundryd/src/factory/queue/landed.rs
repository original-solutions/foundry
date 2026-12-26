use std::collections::BTreeSet;

use super::history::Past;
use super::members::Gathered;
use super::rules::BETWEEN_ASKS_MS;
use crate::factory::github::TrackerError;
use crate::factory::runs::{RunContext, RunError};

const READS_A_PASS: usize = 10;
const READS_A_TIP: u32 = 2;

#[derive(Clone, Debug)]
pub(super) struct Read {
    merged: Option<(String, String)>,
    open: bool,
    tip: String,
    at_ms: u64,
    times: u32,
}

impl Read {
    fn due(&self, tip: &str, member: bool, now: u64) -> bool {
        if self.merged.is_some() || !(self.open || member) {
            return false;
        }
        self.tip != tip
            || self.times < READS_A_TIP && now.saturating_sub(self.at_ms) >= BETWEEN_ASKS_MS
    }
}

pub(super) enum Landed {
    By(u64, String),
    Nobody,
    NotAllRead,
}

pub(super) fn as_the_tip(
    ctx: &RunContext<'_>,
    gathered: &Gathered,
    pasts: &[(u64, &Past)],
    tip: &str,
) -> Result<Landed, RunError> {
    let members = gathered.members.iter().map(|member| member.pull);
    let mut asked: BTreeSet<u64> = BTreeSet::new();
    let mut reads = 0;
    let mut unread = None;
    let mut more = false;
    for (at, pull) in members
        .chain(gathered.ended.keys().rev().copied())
        .enumerate()
    {
        if !asked.insert(pull) || !may_have_landed(pasts, pull, tip) {
            continue;
        }
        let kept = ctx.reads().queue.landed.get(&pull).cloned();
        let now = ctx.ledger.now_ms();
        let member = at < gathered.members.len();
        let due = kept.as_ref().is_none_or(|kept| kept.due(tip, member, now));
        let read = match kept {
            Some(kept) if !due => kept,
            Some(kept) if reads == READS_A_PASS && kept.tip == tip => kept,
            _ if reads == READS_A_PASS => {
                more = true;
                continue;
            }
            kept => {
                reads += 1;
                match read(ctx, pull, tip, kept.as_ref()) {
                    Ok(read) => read,
                    Err(fault) => {
                        unread = Some(fault);
                        continue;
                    }
                }
            }
        };
        if let Some((head, sha)) = read.merged
            && sha == tip
        {
            return Ok(Landed::By(pull, head));
        }
    }
    match unread {
        Some(fault) => Err(fault),
        None if more => Ok(Landed::NotAllRead),
        None => Ok(Landed::Nobody),
    }
}

fn read(ctx: &RunContext<'_>, pull: u64, tip: &str, kept: Option<&Read>) -> Result<Read, RunError> {
    let (merged, open) = match ctx.tracker()?.pull_to_merge(ctx.repo(), pull) {
        Ok(found) => {
            let sha = found.merge_commit_sha.filter(|_| found.merged);
            (
                sha.map(|sha| (found.head_sha, sha)),
                found.open || found.merged,
            )
        }
        Err(TrackerError::NotFound { .. } | TrackerError::Auth { .. }) => (None, true),
        Err(fault) => return Err(fault.into()),
    };
    let times = kept
        .filter(|kept| kept.tip == tip)
        .map_or(0, |kept| kept.times);
    let read = Read {
        merged,
        open,
        tip: tip.to_owned(),
        at_ms: ctx.ledger.now_ms(),
        times: times + 1,
    };
    ctx.reads().queue.landed.insert(pull, read.clone());
    Ok(read)
}

fn may_have_landed(pasts: &[(u64, &Past)], pull: u64, tip: &str) -> bool {
    let found = pasts.iter().find(|(of, _)| *of == pull);
    let Some((_, past)) = found.filter(|(_, past)| past.merged.is_none()) else {
        return false;
    };
    let passed = past.made.iter().rfind(|made| past.passed.contains(&made.k));
    passed.is_some_and(|made| !stands_on(pasts, &made.on, tip))
}

fn stands_on(pasts: &[(u64, &Past)], on: &str, tip: &str) -> bool {
    let mut on = on;
    for _ in 0..=pasts.len() {
        if on == tip {
            return true;
        }
        let below = pasts
            .iter()
            .flat_map(|(_, past)| &past.made)
            .find(|made| made.content.commit == on);
        let Some(below) = below else {
            return false;
        };
        on = &below.on;
    }
    false
}
