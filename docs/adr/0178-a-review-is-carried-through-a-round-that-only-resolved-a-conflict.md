# 178. A review is carried through a round that only resolved a conflict

Status: accepted, 2026-12-30

## Context

Every new head of a factory pull request was reviewed. That includes the head a build session pushes after it merges the default branch in to resolve a conflict. The change under review is the same one, and a reviewer has already passed it, but the pull request left the merge queue for a whole review round. While it waited another pull request could merge and conflict with it again.

On 2026-12-30 Tom decided that a conflict the merge queue finds is resolved and then merged, without waiting (#2579).

## Decision

- A round that only resolved a conflict with the default branch keeps the review its head had passed. The new head goes to `factory:pr-open` once its required checks are green. No review session, review-gate round or council runs on it. A carried pass counts under every kind of review that is on: `review-gate`, `shadow` and `council`. It holds for a round the queue, the factory or a person's press started.
- The required checks are never carried. A carried head with a red or missing required check does not reach `factory:pr-open`.
- Every condition is read from the ledger or from GitHub, and one that does not hold means the head is reviewed as any head is. `docs/specs/P2b-review-stage.md`, "Feedback rounds", lists them. A GitHub read that fails for another reason than "not found" is asked again on the next pass, and decides nothing.
- The commits the round started from are recorded in `resolve-conflicts-from`, just before the round is decided. Only the decision that follows the step may use it, so a record left by a decision that was never made carries nothing. The new head must hold both commits. Reading the default branch's tip later would name a commit the session was never asked to merge.
- What the session pushed is judged from the commits, and not from what the session says. From the new head back to the reviewed one there may be only merges of the default branch, at most five, and each may touch only files its own sides changed. An extra commit, or a merge that also edits a file neither side changed, would otherwise reach the default branch unread. Each merge is compared with both of its parents, because one that adds nothing of its own differs from each parent only by what the other brought.
- The default branch is the base branch the run recorded at launch, not the one the pull request names at the time. Anyone who can edit the pull request can aim it at another branch for the length of a round and back again, and the merge of that branch would then look like a resolved conflict. So the round is recorded only while the pull request is on the run's own base branch, and every commit a merge took in must be on that branch when the carry is decided, the one the round was asked to merge included.
- A changed path that is a symbolic link or a submodule is never carried, whether it is one on the new head or on the default branch's commit it merged. A link can put a file's content under another path, a submodule's content is in another repository, and the comparison sees only paths. A tree listing GitHub cuts short cannot rule either out, so the head is reviewed.
- A refused carry is kept in the daemon's memory for the attempt and the head, and not in the ledger. A head can wait many passes for its review, and each would repeat every GitHub read. A restart only costs those reads once more.
- A review requested on any head of the round ends the carry for the rest of it. A later head would otherwise inherit the older pass over a review that was still running or had found something.
- The pass is a step of its own, `review-carried`, and not a copy of the review's step. A reader can tell the head a reviewer read from the head that inherited the pass, and a build that does not know the step counts the head as not reviewed.
- After a second conflict the step still names the head that was really reviewed. The files the review read are taken from that head too, so a protected path that only the resolution touched is still held by the queue (ADR 0165).
- A carried head is not a council pass. ADR 0148's merge under `autonomy: merge` still needs a council on the head it merges. ADR 0165's "the project's own review must have passed the head" is met by a carried review.

## Consequences

- Accepted cost: a wrong conflict resolution that passes the required checks is not read by a reviewer. It can only be in a file that both the pull request and the default branch had changed. The results comment on the pull request says that no reviewer read the new head.
- A person who types in the session's terminal during a conflict round is not seen, because the ledger does not record it. What they change is carried with the resolution. An instructor's comment and an edit of the issue's body are recorded, and both bring the review back.
- A round that was decided by an earlier build has no `resolve-conflicts-from` step, so its head is reviewed.
- A conflict round is also reviewed when its pull request changes 300 files or more, when the default branch moved by that much, or when the session committed anything beside the merge.
- A round whose turn was started again after a stuck stop is reviewed, although its session may only have resolved the conflict.

## Code

- `crates/foundryd/src/factory/runs/gating/carrying.rs`: `carry_review`, `conflict_round`, `really_reviewed`, `only_conflicts_moved_the_head`, `words_reached`, `only_resolved`, `merges_since`, `only_joins_its_sides`, `changes_no_link`, `holds`
- `crates/foundryd/src/factory/runs/gating/reviewing.rs`: `advance_review`, `review_passed`
- `crates/foundryd/src/factory/runs/gating.rs`: `gate_pass`, `reviewed_files`
- `crates/foundryd/src/factory/runs/feedback.rs`: `conflicts_round`
- `crates/foundryd/src/factory/github/read.rs`: `tree_links`, `MAX_COMPARED_FILES`
- `crates/foundryd/src/factory/ledger/steps.rs`: `ReviewCarried`, `ConflictsRound`
- `crates/foundryd/src/factory/gate.rs`: `carried_line`
- `web/src/flow/gateLog.ts`: `review-carried`
