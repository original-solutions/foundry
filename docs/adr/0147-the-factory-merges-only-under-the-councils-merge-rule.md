# 147. The factory merges a pull request only under the council's merge rule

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
- Work the builder still owes, an instructor's comment nobody has acted on, or a closed issue stops the send. The pause settings are read from the store again right before it, after the squash message.
- The factory merges a head only when every instructor's review, pull request comment, issue comment and body edit has demonstrably been delivered to a build session, whatever moment it was written. Feedback that was not, and that no later step will deliver, is final for that head. That includes text the factory cannot forward because somebody else edited it, and a round that was decided and never launched, or whose session never finished a turn. A resumed run answers for every run whose session it continues. An approving review's text and an edit by somebody who is not an instructor are not instructions, as in P2.
- A text counts as delivered only on proof in the ledger that a session took it: a send known typed, or a turn read of a session launched with it. An intent, a send whose answer was lost, and a record written before the session had the text are not proof. The merge asks `Delivered`, which is built from proof alone. A feedback round asks what was already attempted, so that it never sends a text twice, and the merge never uses that answer to call a text delivered.
- A factory marker hides a text from this check only when the text was never edited, or when its last editor and every edit GitHub lists are an instructor's. The factory reads the newest 100 edits of an issue comment or an inline review comment, and the newest 20 of a review or a comment in the pull request's conversation. A longer history of only instructors' edits is trusted, because the factory edits its own status comment often and would otherwise hold its own merge.
- One merge is sent for a head at most. After a restart or a lost answer the coordinator reads the pull request and records what it finds. It never sends a second merge.
- A person's merge from the Flow board is unchanged.

## Code

- `crates/foundryd/src/factory/council.rs`: `MergeFacts`, `conditions`, `decide`, `Decision`, `NOT_MERGED`, `MERGE_LOST`, `merged_marker`
- `crates/foundryd/src/factory/config.rs`: `Autonomy`, `MergeConfig`, `MergeNote`, `read_merge`, `protected_prefix`
- `crates/foundryd/src/factory/github/write.rs`: `SquashMerge`, `squash_merge`, `squash_message`
- `crates/foundryd/src/factory/github/read.rs`: `PullHead`, `pull_head`, `PrFeedback`, `Hidden`, `marker_is_instructors`
- `crates/foundryd/src/factory/ledger/steps.rs`: `MergeSent`, `MergeHeld`, `MergeRecorded`, `MergeCommented`
- `crates/foundryd/src/factory/runs/feedback.rs`: `BeforeMerge`, `before_a_merge`, `already_sent`
- `crates/foundryd/src/factory/runs/delivered.rs`: `Delivered`
- `crates/foundryd/src/factory/runs/resumed.rs`: `conversation`
- `crates/foundryd/src/factory/runs/merging.rs`: `advance`, `send`, `recover`, `merged_by_the_factory`
