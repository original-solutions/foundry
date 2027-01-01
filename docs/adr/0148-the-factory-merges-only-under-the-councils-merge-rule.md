# 148. The factory merges a pull request only under the council's merge rule

Status: accepted, 2026-12-23. Amended by [ADR 0165](0165-a-merge-queue-on-auto-merges-without-the-councils-evidence.md): a project whose merge queue is on `auto` merges on the queue's own evidence. Amended by [ADR 0181](0181-a-merge-queue-on-automatic-asks-nobody.md): the rule on an instructor's words is for `autonomy: merge` only, and no merge queue reads them. Amended by [ADR 0209](0209-the-factory-follows-the-council-s-gate.md): the council's gate in Settings can make the council the reviewer, and still only `review: council` in the file gives the right to merge.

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
- The invariant: the factory merges only a pull request no instructor has written on, for an issue no instructor has written on since GitHub shows it was first set to `factory:ready`. Whether a session was given the words does not matter. Both the words and that moment are read from GitHub, when the factory is about to merge. Nothing in the ledger can move the moment: not an attempt's number, what it resumed from, whether it launched, or a ledger that was lost or built again. Otherwise a person merges, and that is final for the head.
- An earlier design merged once the ledger proved that every instruction had been delivered to a build session. It was dropped for two reasons. Delivery does not show that the person is satisfied with what the session then did. And proof of delivery kept having gaps: each of six review rounds found another way a merge could pass over pending words, the last an instruction edited into a comment that had already been delivered.
- On the pull request, at any time, an instructor's review in any state (a dismissed one too), inline comment or conversation comment holds. One review is exempt: an approval with an empty body and no inline comment of an instructor's.
- On the issue, a comment of an instructor's written or last edited at or after that moment holds, and so does any edit of the issue body by an instructor since then, judged by its editors and not by the issue's author or its last editor. So does a rename of the issue's title by an instructor since then. A history of body edits that is cut off or cannot be read for that time holds.
- A comment or a review is judged by its author alone, whoever edited it later. No factory marker and no recorded id exempts one. The factory posts as its GitHub App, which is no instructor. A project whose factory posts with an instructor's own login never merges by itself: give the factory its App first.
- The moment is the earliest `factory:ready` label event on the issue's timeline. An issue is claimed only once it carries that label, so no attempt can start before it, and setting the label again later does not move it. A person who sets the label has the issue in front of them, so what was written before it holds nothing. An instructor's comment between the label and the claim, or between two attempts, holds, an answer to the factory's question too. The words and the label carry GitHub's own times, so no allowance is made for clock skew, and the same second counts as after. When the timeline shows no such event, or its list of label and rename events is cut off (100 or more), the moment is not known: the merge fails, final for the head, and the card says so.
- Two earlier designs took the moment from the ledger. The first walked the chain of resumed runs back from the run that passed; it stopped at an attempt that never launched, and it did not count an instruction written before a fresh attempt. The second took the start of the issue's first attempt; a coordinator whose ledger had lost the earlier runs numbered its own run 1, adopted the pull request they left open, and would have merged over an instruction written during them. Both were dropped because the ledger can hold less than what happened. Counting every word ever written on the issue was rejected too: it would hold each issue an instructor discussed or edited before approving it.
- It is the last read before the facts are read again for the send, on every page. A read that fails merges nothing and is made again. Deleting a comment before that read withdraws it. Once the read has held a head, only a new head is looked at again.
- Out of scope: an instructor's edit of the pull request's title or body, or of somebody else's comment, which P2 does not treat as instructions; words written elsewhere; and words written between the last read and the send.
- One merge is sent for a head at most. After a restart or a lost answer the coordinator reads the pull request and records what it finds. It never sends a second merge.
- The merge queue has two exceptions to that (`docs/specs/merge-queue.md`, "The merge"). The coordinator writes `queue-refused` for every merge GitHub refuses in the queue, and never sends a head again after a refusal or a lost answer by itself, except in the first case here:
  - The refusal came because the default branch's tip had moved since the last read, or because GitHub no longer says the pull request is mergeable. Nothing merged, the pull request keeps its place, and it is read again on the next pass, where the same head may be sent again or goes back to its session for a conflict. The coordinator decides this when the refusal arrives, so a tip that moves later does not turn another refusal into this one. A pull request that cannot be read then counts as this one too, because the next pass reads it again before it sends. A tip that cannot be read then does not, and GitHub's words decide.
  - After any other refusal, or a lost answer, the queue holds the head, and the hold outlives the pull request leaving the queue. When a person's press names that hold, the same head may join again and be sent again.
- A project that merges under `autonomy: merge` has neither exception.
- A person's merge from the Flow board is unchanged.

## Code

- `crates/foundryd/src/factory/council/merge_rule.rs`: `MergeFacts`, `conditions`, `decide`, `Decision`, `NOT_MERGED`, `INSTRUCTOR_WROTE`, `READY_NOT_SHOWN`, `MERGE_LOST`
- `crates/foundryd/src/factory/council/comments.rs`: `merged_marker`
- `crates/foundryd/src/factory/config.rs`: `Autonomy`, `MergeConfig`, `MergeNote`, `read_merge`, `protected_prefix`
- `crates/foundryd/src/factory/github/write.rs`: `SquashMerge`, `squash_merge`, `squash_message`
- `crates/foundryd/src/factory/github/read.rs`: `PullHead`, `pull_head`, `InstructorWords`, `instructor_wrote`, `first_ready`
- `crates/foundryd/src/factory/ledger/steps.rs`: `MergeSent`, `MergeHeld`, `MergeRecorded`, `MergeCommented`, `QueueRefused`, `QueueHeld`
- `crates/foundryd/src/factory/runs/feedback.rs`: `waiting`
- `crates/foundryd/src/factory/runs/merging.rs`: `advance`, `send`, `recover`, `merged_by_the_factory`, `written`
- `crates/foundryd/src/factory/queue/drive/merge.rs`: `merge`, `refused`, `judged_again`
