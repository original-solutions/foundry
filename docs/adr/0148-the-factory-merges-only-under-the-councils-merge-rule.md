# 148. The factory merges a pull request only under the council's merge rule

Status: accepted, 2026-12-23

## Context

Until now a person merged every pull request the factory built. `docs/specs/gate-session.md`, Out, said it: "The factory never merges unasked: no factory path sends the merge call". `docs/specs/flow-board.md`, Out of scope, left out "The factory merging a pull request on its own, at any size or confidence", and `docs/specs/unattended-work.md` B1 made it a boundary of unattended work. No ADR recorded the rule.

The council review (`docs/specs/council.md`) gives each pull request three independent seats, each with its own verdict on the change's value and risk. With that evidence, checks bound to the pull request's own workflow runs and a ruleset the merging login cannot bypass, a small change can land safely with nobody present. This record reverses the old rule for that case only.

## Decision

- The factory merges with no person only when the default branch's `.dw/config.yml` sets `review: council` and `autonomy: merge`, and every condition of council.md CN8 holds when checked again right before the send. The keys are never read from a pull request's head.
- It merges per project, and only after CN11's shadow evidence. Tom turns it on. No issue sets it.
- It merges through `PUT /repos/{owner}/{repo}/pulls/{n}/merge` with `merge_method: squash` and `sha` set to the reviewed head, after a `merge-sent` ledger step. It never passes an admin override and never enables auto-merge or a merge queue (CN9).
- Missing evidence never merges. A condition that fails is final for that head, and the card says which one.
- A check counts only from a workflow run of the pull request's own branch and repository. None counts when the pull request was retargeted or shares its head branch with another, because GitHub's list of a run's pull requests is by head and is not a record of what the run tested.
- Work the builder still owes, or a closed issue, stops the send. The pause settings are read from the store again right before it, after the squash message.
- The factory merges only a pull request no instructor has written on, for an issue no instructor has written on since its build began. Whether a session was given the words does not matter. Otherwise a person merges, and that is final for the head.
- An earlier design merged once the ledger proved that every instruction had been delivered to a build session. It was dropped for two reasons. Delivery does not show that the person is satisfied with what the session then did. And proof of delivery kept having gaps: each of six review rounds found another way a merge could pass over pending words, the last an instruction edited into a comment that had already been delivered.
- On the pull request, at any time, an instructor's review in any state (a dismissed one too), inline comment or conversation comment holds. One review is exempt: an approval with an empty body and no inline comment of an instructor's.
- On the issue, a comment of an instructor's written or last edited since the build began holds, and so does any edit of the issue body by an instructor since then, judged by its editors and not by the issue's author or its last editor. So does a rename of the issue's title by an instructor since then. A history of body edits, or a list of renames, that is cut off or cannot be read for that time holds.
- A comment or a review is judged by its author alone, whoever edited it later. No factory marker and no recorded id exempts one. The factory posts as its GitHub App, which is no instructor. A project whose factory posts with an instructor's own login never merges by itself: give the factory its App first.
- The build began when the issue's first attempt started, less one minute for clock skew. What a later attempt resumed from, or whether it ever launched, does not move it. So an instructor's comment between two attempts holds, an answer to the factory's question too. The start is worked out from the ledger before anything is read from GitHub. A ledger without the issue's first attempt fails the merge, final for the head, and the card says so.
- An earlier design walked the chain of resumed runs back from the run that passed. It was dropped because the walk stopped at an attempt that never launched, and because an instruction written before a fresh attempt was not counted. The issue's first attempt is the earliest any of its runs can start, so no history of attempts can hide an instruction.
- It is the last read before the facts are read again for the send, on every page. A read that fails merges nothing and is made again. Deleting a comment before that read withdraws it. Once the read has held a head, only a new head is looked at again.
- Out of scope: an instructor's edit of the pull request's title or body, or of somebody else's comment, which P2 does not treat as instructions; words written elsewhere; and words written between the last read and the send.
- One merge is sent for a head at most. After a restart or a lost answer the coordinator reads the pull request and records what it finds. It never sends a second merge.
- A person's merge from the Flow board is unchanged.

## Code

- `crates/foundryd/src/factory/council.rs`: `MergeFacts`, `conditions`, `decide`, `Decision`, `NOT_MERGED`, `INSTRUCTOR_WROTE`, `BUILD_START_UNKNOWN`, `MERGE_LOST`, `merged_marker`
- `crates/foundryd/src/factory/config.rs`: `Autonomy`, `MergeConfig`, `MergeNote`, `read_merge`, `protected_prefix`
- `crates/foundryd/src/factory/github/write.rs`: `SquashMerge`, `squash_merge`, `squash_message`
- `crates/foundryd/src/factory/github/read.rs`: `PullHead`, `pull_head`, `instructor_wrote`
- `crates/foundryd/src/factory/ledger/steps.rs`: `MergeSent`, `MergeHeld`, `MergeRecorded`, `MergeCommented`
- `crates/foundryd/src/factory/runs/feedback.rs`: `waiting`
- `crates/foundryd/src/factory/runs/merging.rs`: `advance`, `send`, `recover`, `merged_by_the_factory`, `written`, `build_began`
