# 152. A merged pull request holds its issue until an instructor edits the body

Status: accepted, 2026-12-24

## Context

A pull request that says `Refs #N` leaves issue N open when it merges. Someone then set `factory:ready` on such an issue, and a run started with nothing to build. Seven runs got stuck that way in one week (#2234).

The factory needs a sign that something is left to build. A label cannot be the sign, because the label is what started those runs. A comment cannot either: on #1933 an instructor's comment said the issue was out of the factory, and 13 minutes later the label was set again.

## Decision

- An issue with a merged pull request from one of its runs is not claimed and not resumed. Only an edit of the issue's body by an instructor, made after the newest such merge, lifts this. The body is what a run builds from, so the edit is also where the remaining work gets written down.
- Both times are GitHub's. An edit in the same second as the merge does not lift the hold, because it cannot be shown to come after it.
- Merges and edits are read from GitHub in one call at each claim and resume. The ledger is not used to decide that a pull request merged: a run can end before its pull request does, and then no record says so. The ledger gives only the pull request numbers and branches to ask about. A branch is asked about too, because a pull request can exist that no record names. A pull request from a fork is left out, since anyone can give a fork's branch that name.
- An answer that is missing, cut off or not understood is never taken as "not merged" or "not edited". The issue waits, and the next pass reads again.
- The comment comes before the label move. A hidden marker in it names the pull request, and the factory looks for that marker among its own comments, so a restart or a new coordinator does not post it again.
- The Director's retry has a stricter rule of its own (`docs/specs/director.md`, D9b): it is not sent once a pull request of the issue's runs has merged, and no edit changes that. This hold covers the merge that lands after the retry set `factory:ready`: the claim holds it. An answer the Director drafted has no such rule, so it can be sent after the merge, and the claim holds it whenever the merge came. The hold also ends the Director's authorisation, so the `factory:ready` set after the edit is judged as the person's who set it.
- The marker alone does not show that the hold moved an issue: it stays on the issue after the hold is lifted. A recorded resume ends as held only while the issue is open, carries `factory:proposed` and is still held for the pull request the marker names. Any other move away from `factory:stuck` ends the resume as withdrawn.
- A resume its machine has already started is left to run, because holding it would leave a session at work with no run.

## Consequences

- An instructor who wants a rebuild must edit the body, even when their comments already say what is owed. The comment on the issue says so.
- That edit also counts as an instructor's word on the issue, so the factory does not merge the issue's next pull request by itself (ADR 0148).
- Every claim of an issue that ran before costs one more GitHub call. An issue with no earlier run costs none.
- An instructor's edit that only fixes a typo lifts the hold as well.

## Code

- `crates/foundryd/src/factory/merged_hold.rs`: `judge`, `put_back`
- `crates/foundryd/src/factory/github/read.rs`: `merged_hold`, `judge_merged_hold`
- `crates/foundryd/src/factory/runs/start.rs`: `held_for_a_merge`, `retire_readied`
- `crates/foundryd/src/factory/runs/resumed.rs`: `held_for_a_merge`, `issue_allows`, `moved_by_the_hold`
